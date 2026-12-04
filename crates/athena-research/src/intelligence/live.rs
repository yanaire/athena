//! Paged literature retrieval and immutable project-local observations.
use super::{digest, invalid, Library, Provider, Result};
use crate::discovery::{self, Paper, Search};
use athena_core::{network::NetworkPolicy, EngineError};
use athena_providers::network::{
    build_client_builder, proxy_response_error, proxy_transport_error,
};
use athena_runtime::CancellationToken;
use athena_storage::{
    publication::{Publication, Receipt},
    DesktopStore,
};
use reqwest::{header, Client, RequestBuilder, Url};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    net::SocketAddr,
    sync::LazyLock,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{sync::Mutex, time::Instant};

const MAX_BODY: usize = 2 * 1024 * 1024;
const MAX_TRIES: u32 = 3;

#[derive(Default)]
pub struct Credentials {
    pub contact_email: Option<String>,
    pub openalex_key: Option<String>,
    pub semantic_key: Option<String>,
    pub ncbi_key: Option<String>,
}

impl Credentials {
    pub fn from_env() -> Self {
        let get = |name| std::env::var(name).ok().filter(|s| !s.trim().is_empty());
        Self {
            contact_email: get("ATHENA_LITERATURE_EMAIL"),
            openalex_key: get("OPENALEX_API_KEY"),
            semantic_key: get("SEMANTIC_SCHOLAR_API_KEY"),
            ncbi_key: get("NCBI_API_KEY"),
        }
    }

    fn missing(&self, provider: Provider) -> Option<&'static str> {
        let empty = |key: &Option<String>| key.as_deref().is_none_or(|k| k.trim().is_empty());
        match provider {
            Provider::OpenAlex if empty(&self.openalex_key) => Some("OPENALEX_API_KEY"),
            Provider::SemanticScholar if empty(&self.semantic_key) => {
                Some("SEMANTIC_SCHOLAR_API_KEY")
            }
            Provider::Pubmed | Provider::Unpaywall
                if !self.contact_email.as_deref().is_some_and(|s| {
                    s.len() <= 254
                        && !s.chars().any(|c| c.is_whitespace() || c.is_control())
                        && s.split_once('@').is_some_and(|(a, b)| {
                            !a.is_empty() && !b.is_empty() && !b.contains('@')
                        })
                }) =>
            {
                Some("ATHENA_LITERATURE_EMAIL")
            }
            _ => None,
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub struct PageQuery {
    pub provider: String,
    pub query: String,
    pub limit: usize,
    pub cursor: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Page {
    pub search: Search,
    pub cursor: Option<String>,
    pub next: Option<String>,
    /// Request targets omit query strings and credentials. Hashes cover the exact response bodies.
    pub responses: Vec<ResponseDigest>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ResponseDigest {
    pub endpoint: String,
    pub sha256: String,
}

#[derive(Debug, Serialize)]
#[serde(tag = "status")]
pub enum SearchStatus {
    Ready {
        receipt: Receipt,
        cached: bool,
        page: Box<Page>,
    },
    PendingCredentials {
        provider: String,
        required: &'static str,
    },
}

pub struct LiveClient {
    client: Client,
    fixture: Option<SocketAddr>,
}

// Keep a single in-flight request per provider across desktop commands, including body reads.
static GATES: LazyLock<[Mutex<Option<Instant>>; 7]> =
    LazyLock::new(|| std::array::from_fn(|_| Mutex::new(None)));

fn malformed() -> EngineError {
    EngineError::new(
        "invalid_metadata",
        "The literature service returned an invalid page.",
    )
}
fn cancelled() -> EngineError {
    EngineError::new("cancelled", "Literature retrieval was cancelled.")
}
fn check(token: &CancellationToken) -> Result<()> {
    if token.is_cancelled() {
        Err(cancelled())
    } else {
        Ok(())
    }
}
fn transport(cause: reqwest::Error) -> EngineError {
    proxy_transport_error(&cause).unwrap_or_else(|| {
        EngineError::new(
            "literature_transport",
            "The literature service was unreachable.",
        )
    })
}
fn encoded(value: &impl Serialize) -> Result<Vec<u8>> {
    serde_json::to_vec(value).map_err(|_| malformed())
}
fn decode<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    serde_json::from_slice(bytes).map_err(|_| malformed())
}
fn now() -> Result<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|t| t.as_secs())
        .map_err(|_| invalid("System clock precedes Unix epoch."))
}

impl LiveClient {
    pub fn new(policy: &NetworkPolicy) -> Result<Self> {
        Self::build(policy, None)
    }
    /// Test transport restricted to a numeric loopback socket. Never selected by IPC or environment.
    pub fn loopback(addr: SocketAddr) -> Result<Self> {
        if !addr.ip().is_loopback() || addr.port() == 0 {
            return Err(invalid("Fixtures require a loopback socket."));
        }
        Self::build(&NetworkPolicy::default(), Some(addr))
    }
    fn build(policy: &NetworkPolicy, fixture: Option<SocketAddr>) -> Result<Self> {
        let client = build_client_builder(policy)?
            .https_only(fixture.is_none())
            .user_agent("AthenaResearch/0.1 (https://github.com/yanaire/athena)")
            .connect_timeout(Duration::from_secs(8))
            .timeout(Duration::from_secs(25))
            .build()
            .map_err(transport)?;
        Ok(Self { client, fixture })
    }

    fn endpoint(&self, provider: Provider) -> Result<Url> {
        let url = Url::parse(provider.adapter().endpoint).map_err(|_| malformed())?;
        if let Some(addr) = self.fixture {
            return Url::parse(&format!("http://{addr}{}", url.path())).map_err(|_| malformed());
        }
        Ok(url)
    }

    pub(crate) async fn open_full_text(&self, id: &str) -> Result<(String, Vec<u8>)> {
        if super::pmcid(id).as_deref() != Some(id) {
            return Err(invalid("Select a canonical PMC accession."));
        }
        let provider = Provider::EuropePmc;
        let url = self
            .endpoint(provider)?
            .join(&format!("{id}/fullTextXML"))
            .map_err(|_| malformed())?;
        let request = self
            .client
            .get(url.clone())
            .timeout(Duration::from_secs(12))
            .header(header::ACCEPT, "application/xml, text/xml");
        match self.body(provider, request, &url, &mut Vec::new()).await {
            Ok(bytes) => return Ok((url.to_string(), bytes)),
            Err(error) if matches!(error.code, "literature_transport" | "discovery_not_found") => {}
            Err(error) => return Err(error),
        }

        let provider = Provider::Pubmed;
        let mut url = self
            .endpoint(provider)?
            .join("efetch.fcgi")
            .map_err(|_| malformed())?;
        url.query_pairs_mut()
            .append_pair("db", "pmc")
            .append_pair("id", &id[3..]);
        let request = self
            .client
            .get(url.clone())
            .header(header::ACCEPT, "application/xml, text/xml");
        let bytes = self.body(provider, request, &url, &mut Vec::new()).await?;
        Ok((url.to_string(), bytes))
    }

    pub async fn search(
        &self,
        store: &DesktopStore,
        project: &str,
        input: &PageQuery,
        credentials: &Credentials,
        token: &CancellationToken,
    ) -> Result<SearchStatus> {
        store.require_project(project)?;
        check(token)?;
        let provider = Provider::parse(&input.provider)?;
        let query = provider.normalize_query(&input.query)?;
        if !(1..=20).contains(&input.limit) {
            return Err(invalid("Select a page size of 1 to 20."));
        }
        let cursor = input.cursor.as_deref();
        if let Some(s) = cursor {
            if s.is_empty()
                || s.len() > 4096
                || s.chars().any(char::is_control)
                || match provider {
                    Provider::OpenAlex | Provider::EuropePmc => false,
                    Provider::Unpaywall => true,
                    Provider::SemanticScholar => s.parse::<usize>().map_or(true, |n| n >= 1000),
                    _ => s.parse::<usize>().map_or(true, |n| n >= 10000),
                }
            {
                return Err(invalid("Invalid provider page cursor."));
            }
        }
        let url = self.endpoint(provider)?;
        let retrieved = now()?;
        let key = digest(&encoded(&(
            1,
            provider.adapter().name,
            url.as_str(),
            &query,
            input.limit,
            cursor,
            retrieved / 3600,
        ))?);
        let name = format!("literature-page-{key}.json");
        match store.publication(project, &name, 1) {
            Ok((receipt, bytes)) => {
                let page = decode(&bytes)?;
                check(token)?;
                return Ok(SearchStatus::Ready {
                    receipt,
                    cached: true,
                    page,
                });
            }
            Err(e) if e.code == "publication_not_found" => (),
            Err(e) => return Err(e),
        }
        if let Some(required) = credentials.missing(provider) {
            return Ok(SearchStatus::PendingCredentials {
                provider: input.provider.clone(),
                required,
            });
        }
        let page = token
            .run_until_cancelled(self.fetch(provider, &query, input, credentials, url))
            .await
            .ok_or_else(cancelled)??;
        let bytes = encoded(&page)?;
        let [receipt] = store
            .publish_bundle_checked(
                project,
                None,
                &[Publication {
                    name: &name,
                    media_type: "application/json",
                    bytes: &bytes,
                }],
                || check(token),
            )?
            .try_into()
            .map_err(|_| malformed())?;
        Ok(SearchStatus::Ready {
            receipt,
            cached: false,
            page: Box::new(page),
        })
    }

    async fn body(
        &self,
        provider: Provider,
        req: RequestBuilder,
        endpoint: &Url,
        responses: &mut Vec<ResponseDigest>,
    ) -> Result<Vec<u8>> {
        let pace = match provider {
            Provider::Arxiv => 3000,
            Provider::SemanticScholar | Provider::Unpaywall | Provider::Crossref => 1000,
            Provider::Pubmed => 350,
            _ => 100,
        };
        let gate = &GATES[provider as usize];
        let mut last = gate.lock().await;
        for attempt in 0..MAX_TRIES {
            if self.fixture.is_none() {
                if let Some(at) = *last {
                    tokio::time::sleep_until(at + Duration::from_millis(pace)).await;
                }
            }
            *last = Some(Instant::now());
            let mut response = req
                .try_clone()
                .ok_or_else(malformed)?
                .send()
                .await
                .map_err(transport)?;
            if let Some(err) = proxy_response_error(&response) {
                return Err(err);
            }
            let code = response.status().as_u16();
            if matches!(code, 429 | 502 | 503 | 504) && attempt + 1 < MAX_TRIES {
                let wait = match response.headers().get(header::RETRY_AFTER) {
                    // If the server supplies a date or a long delay, surface the throttle to the caller.
                    Some(h) => h
                        .to_str()
                        .ok()
                        .and_then(|s| s.parse::<u64>().ok())
                        .filter(|n| *n <= 30)
                        .map(Duration::from_secs),
                    None => Some(Duration::from_millis(250 << attempt)),
                };
                if let Some(wait) = wait {
                    drop(response);
                    tokio::time::sleep(wait).await;
                    continue;
                }
            }
            if code != 200 {
                return Err(EngineError::new(
                    match code {
                        429 => "rate_limited",
                        401 | 403 => "discovery_auth",
                        404 => "discovery_not_found",
                        _ => "discovery_http",
                    },
                    format!("Literature service returned HTTP {code}."),
                ));
            }
            let mut bytes = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(transport)? {
                if chunk.len() > MAX_BODY - bytes.len() {
                    return Err(EngineError::new(
                        "response_limit",
                        "Literature response exceeds 2 MiB.",
                    ));
                }
                bytes.extend_from_slice(&chunk);
            }
            responses.push(ResponseDigest {
                endpoint: endpoint.to_string(),
                sha256: digest(&bytes),
            });
            return Ok(bytes);
        }
        unreachable!("the last HTTP response is returned")
    }

    async fn fetch(
        &self,
        provider: Provider,
        term: &str,
        input: &PageQuery,
        creds: &Credentials,
        mut url: Url,
    ) -> Result<Page> {
        use Provider::*;
        let limit = input.limit;
        let size = limit.to_string();
        let cursor = input.cursor.as_deref();
        let offset = cursor.unwrap_or("0");
        let mark = cursor.unwrap_or("*");
        let ncbi = |url: &Url| {
            let mut req = self.client.get(url.clone()).query(&[
                ("db", "pubmed"),
                ("retmode", "json"),
                ("tool", "athena"),
                ("email", creds.contact_email.as_deref().unwrap_or_default()),
            ]);
            if let Some(key) = &creds.ncbi_key {
                req = req.query(&[("api_key", key)]);
            }
            req
        };
        if provider == Unpaywall {
            // DOI suffixes can include punctuation and slashes. Encode individual path segments.
            let mut path = url.path_segments_mut().map_err(|_| malformed())?;
            path.pop_if_empty();
            for segment in term.split('/') {
                if matches!(segment, "." | "..") {
                    return Err(invalid("Invalid DOI path."));
                }
                path.push(segment);
            }
        }
        let get = || self.client.get(url.clone());
        let request = match provider {
            Crossref => {
                let mut req = get().query(&[
                    ("query.bibliographic", term),
                    ("rows", &size),
                    ("offset", offset),
                ]);
                if let Some(contact) = &creds.contact_email {
                    req = req.query(&[("mailto", contact)]);
                }
                req
            }
            OpenAlex => get().query(&[
                ("search", term),
                ("per_page", &size),
                ("cursor", mark),
                ("api_key", creds.openalex_key.as_deref().unwrap_or_default()),
            ]),
            Pubmed => ncbi(&url).query(&[("term", term), ("retmax", &size), ("retstart", offset)]),
            EuropePmc => get().query(&[
                ("query", term),
                ("resultType", "core"),
                ("format", "json"),
                ("pageSize", &size),
                ("cursorMark", mark),
            ]),
            SemanticScholar => get()
                .header(
                    "x-api-key",
                    creds.semantic_key.as_deref().unwrap_or_default(),
                )
                .query(&[
                    ("query", term),
                    ("limit", &size),
                    ("offset", offset),
                    (
                        "fields",
                        "title,year,authors,externalIds,isOpenAccess,openAccessPdf",
                    ),
                ]),
            Unpaywall => {
                get().query(&[("email", creds.contact_email.as_deref().unwrap_or_default())])
            }
            Arxiv => get().query(&[
                ("search_query", format!("all:{term}")),
                ("max_results", size),
                ("start", offset.into()),
            ]),
        };
        let mut responses = Vec::new();
        let body = self.body(provider, request, &url, &mut responses).await?;
        let next_offset = |len: usize, total: usize| -> Option<String> {
            let n = offset.parse::<usize>().unwrap_or_default() + len;
            (len > 0 && n < total.min(10000)).then(|| n.to_string())
        };
        let (papers, next) = if provider == Arxiv {
            #[derive(Deserialize)]
            struct Feed {
                #[serde(rename = "totalResults")]
                total: usize,
            }
            let feed: Feed =
                quick_xml::de::from_reader(body.as_slice()).map_err(|_| malformed())?;
            let rows = discovery::parse_arxiv_feed(&body)?;
            let next = next_offset(rows.len(), feed.total);
            (rows, next)
        } else {
            let data: Value = decode(&body)?;
            let rows = |path| {
                data.pointer(path)
                    .and_then(Value::as_array)
                    .ok_or_else(malformed)
            };
            let records = |path| -> Result<Vec<Paper>> {
                rows(path)?
                    .iter()
                    .map(|r| provider.parse_record(r))
                    .collect()
            };
            match provider {
                Crossref => {
                    let papers = records("/message/items")?;
                    let total = data["message"]["total-results"]
                        .as_u64()
                        .ok_or_else(malformed)?;
                    let next = next_offset(papers.len(), total as usize);
                    (papers, next)
                }
                OpenAlex | EuropePmc => {
                    let (items, token) = if provider == OpenAlex {
                        ("/results", "/meta/next_cursor")
                    } else {
                        ("/resultList/result", "/nextCursorMark")
                    };
                    let papers = records(items)?;
                    let next = data
                        .pointer(token)
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty() && *s != mark && !papers.is_empty())
                        .map(str::to_owned);
                    (papers, next)
                }
                SemanticScholar => {
                    let papers = records("/data")?;
                    let next = data["next"]
                        .as_u64()
                        .filter(|n| {
                            *n > offset.parse().unwrap_or_default()
                                && *n < 1000
                                && !papers.is_empty()
                        })
                        .map(|n| n.to_string());
                    (papers, next)
                }
                Unpaywall => {
                    let paper = provider.parse_record(&data)?;
                    if paper.doi.as_deref() != Some(term) {
                        return Err(malformed());
                    }
                    (vec![paper], None)
                }
                Pubmed => {
                    let ids = rows("/esearchresult/idlist")?
                        .iter()
                        .map(|v| {
                            v.as_str()
                                .filter(|id| super::pmid(id).as_deref() == Some(*id))
                                .ok_or_else(malformed)
                        })
                        .collect::<Result<Vec<_>>>()?;
                    let total = data["esearchresult"]["count"]
                        .as_str()
                        .and_then(|n| n.parse().ok())
                        .ok_or_else(malformed)?;
                    if ids.len() > limit {
                        return Err(malformed());
                    }
                    let mut papers = Vec::new();
                    if !ids.is_empty() {
                        let summary = url.join("esummary.fcgi").map_err(|_| malformed())?;
                        let req = ncbi(&summary).query(&[("id", ids.join(","))]);
                        let result: Value =
                            decode(&self.body(provider, req, &summary, &mut responses).await?)?;
                        for id in ids {
                            let record = &result["result"][id];
                            if record["uid"].as_str() != Some(id) {
                                return Err(malformed());
                            }
                            papers.push(provider.parse_record(record)?);
                        }
                    }
                    let next = next_offset(papers.len(), total);
                    (papers, next)
                }
                Arxiv => unreachable!(),
            }
        };
        if papers.len() > limit {
            return Err(malformed());
        }
        Ok(Page {
            search: Search {
                provider: provider.adapter().name.into(),
                query: term.into(),
                retrieved_unix: now()?,
                papers,
            },
            cursor: input.cursor.clone(),
            next,
            responses,
        })
    }
}

fn reopen(store: &DesktopStore, project: &str, pin: &Receipt, media: &str) -> Result<Vec<u8>> {
    if pin.project != project || pin.media_type != media {
        return Err(invalid("Select an edition in the active project."));
    }
    let (receipt, bytes) = store.publication(project, &pin.name, pin.version)?;
    if receipt != *pin {
        return Err(invalid("Edition receipt mismatch."));
    }
    Ok(bytes)
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PaperRef {
    pub page: Receipt,
    pub index: usize,
}

fn selected_record(store: &DesktopStore, project: &str, paper: &PaperRef) -> Result<Search> {
    if !paper.page.name.starts_with("literature-page-") {
        return Err(invalid("Select a literature page."));
    }
    let page: Page = decode(&reopen(store, project, &paper.page, "application/json")?)?;
    let mut search = page.search;
    let provider = Provider::parse(&search.provider)?;
    let row = search
        .papers
        .get(paper.index)
        .ok_or_else(|| invalid("Unknown record index."))?;
    search.papers = vec![provider.parse_record(&row.raw)?];
    Ok(search)
}

pub fn paper_details(store: &DesktopStore, project: &str, paper: &PaperRef) -> Result<Paper> {
    Ok(selected_record(store, project, paper)?.papers.remove(0))
}

pub fn oa_status(store: &DesktopStore, project: &str, paper: &PaperRef) -> Result<Value> {
    let search = selected_record(store, project, paper)?;
    let row = &search.papers[0];
    Ok(
        json!({"access":super::provider::access(Provider::parse(&search.provider)?, row), "url":row.oa_url, "source":paper}),
    )
}

/// Publish one record in the discovery format used by Library, with a backlink to the HTTP page.
pub fn add_to_project(store: &DesktopStore, project: &str, paper: &PaperRef) -> Result<Receipt> {
    let search = selected_record(store, project, paper)?;
    let mut data = serde_json::to_value(&search).map_err(|_| malformed())?;
    data["source_page"] = serde_json::to_value(paper).map_err(|_| malformed())?;
    store.publish(
        project,
        &format!("discovery-{}.json", search.provider),
        "application/json",
        None,
        &encoded(&data)?,
    )
}

#[derive(Debug, Serialize)]
pub struct Citations {
    pub bibtex: String,
    pub csl_json: Vec<Value>,
}

pub fn export_citation(store: &DesktopStore, project: &str, paper: &PaperRef) -> Result<Citations> {
    let search = selected_record(store, project, paper)?;
    let row = &search.papers[0];
    let mut csl =
        json!({"type":"article", "id":row.doi.as_ref().unwrap_or(&row.id), "title":row.title});
    if let Some(doi) = &row.doi {
        csl["DOI"] = json!(doi);
    }
    if let Some(year) = row.year {
        csl["issued"] = json!({"date-parts":[[year]]});
    }
    if !row.authors.is_empty() {
        csl["author"] = Value::Array(
            row.authors
                .iter()
                .map(|name| match name.split_once(", ") {
                    Some((family, given)) => json!({"family":family,"given":given}),
                    None => json!({"literal":name}),
                })
                .collect(),
        );
    }
    Ok(Citations {
        bibtex: discovery::bibliography(&[search]),
        csl_json: vec![csl],
    })
}

pub fn citation_graph(store: &DesktopStore, project: &str, editions: &[Receipt]) -> Result<Value> {
    if editions.len() > 100 {
        return Err(invalid("Select at most 100 discovery editions."));
    }
    let library = Library::load(store, project, editions)?;
    let graph = super::CitationGraph::from_library(&library);
    Ok(json!({"papers":library.papers(),"edges":graph.edges().collect::<Vec<_>>() }))
}

/// The operator attributes an extracted page of a pinned project PDF to a paper.
/// The renderer reads that PDF with PDF.js. The native host authenticates the
/// editions and transcript bytes, but does not independently perform OCR or extraction.
#[derive(Debug, Serialize, Deserialize)]
pub struct PdfPage {
    pub paper: PaperRef,
    pub pdf: Receipt,
    pub page_number: u32,
    pub text: String,
}

fn verify_pdf_page(store: &DesktopStore, project: &str, page: &PdfPage) -> Result<()> {
    paper_details(store, project, &page.paper)?;
    if page.page_number == 0 || page.text.len() > 256 * 1024 || page.text.trim().is_empty() {
        return Err(invalid("Select a numbered PDF page with embedded text."));
    }
    if !reopen(store, project, &page.pdf, "application/pdf")?.starts_with(b"%PDF-") {
        return Err(invalid("Invalid project PDF."));
    }
    Ok(())
}

pub fn save_pdf_page(store: &DesktopStore, project: &str, page: &PdfPage) -> Result<Receipt> {
    verify_pdf_page(store, project, page)?;
    let bytes = encoded(page)?;
    store.publish(
        project,
        &format!("literature-transcript-{}.json", digest(&bytes)),
        "application/json",
        None,
        &bytes,
    )
}

pub fn evidence_viewer(
    store: &DesktopStore,
    project: &str,
    transcript: &Receipt,
) -> Result<PdfPage> {
    let bytes = reopen(store, project, transcript, "application/json")?;
    if transcript.name != format!("literature-transcript-{}.json", digest(&bytes)) {
        return Err(invalid("Select a pinned PDF transcript."));
    }
    let page = decode(&bytes)?;
    verify_pdf_page(store, project, &page)?;
    Ok(page)
}

#[derive(Debug, Serialize)]
pub struct Passage {
    pub paper: PaperRef,
    pub pdf: Receipt,
    pub transcript: Receipt,
    pub page_number: u32,
    pub start_byte: usize,
    pub end_byte: usize,
    pub quote: String,
    pub quote_sha256: String,
}
pub fn source_passage(
    store: &DesktopStore,
    project: &str,
    transcript: &Receipt,
    start_byte: usize,
    end_byte: usize,
) -> Result<Passage> {
    let page = evidence_viewer(store, project, transcript)?;
    let quote = page
        .text
        .get(start_byte..end_byte)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| invalid("Select a nonempty UTF-8 byte range within one PDF page."))?;
    Ok(Passage {
        paper: page.paper,
        pdf: page.pdf,
        transcript: transcript.clone(),
        page_number: page.page_number,
        start_byte,
        end_byte,
        quote: quote.into(),
        quote_sha256: digest(quote.as_bytes()),
    })
}
