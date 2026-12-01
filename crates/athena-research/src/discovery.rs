//! Explicit, bounded searches against the named provider's official endpoint.
//! A location supplied by a record is metadata. Retrieval never follows it.
use athena_core::{network::NetworkPolicy, EngineError};
use athena_providers::network::{
    build_client_builder, proxy_response_error, proxy_transport_error,
};
use reqwest::{Client, RequestBuilder};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

type Result<T> = std::result::Result<T, EngineError>;
const MAX_BODY: usize = 2 * 1024 * 1024;
fn error(code: &'static str, text: &str) -> EngineError {
    EngineError::new(code, text)
}
fn malformed() -> EngineError {
    error(
        "invalid_metadata",
        "The literature service returned an invalid record set.",
    )
}
fn client() -> Result<Client> {
    build_client_builder(&NetworkPolicy::from_env()?)?
        .user_agent("AthenaResearch/0.1 (https://github.com/yanaire/athena)")
        .timeout(Duration::from_secs(25))
        .build()
        .map_err(|_| malformed())
}
pub fn doi(value: &str) -> Option<String> {
    let mut v = value.trim().to_ascii_lowercase();
    for prefix in ["https://doi.org/", "http://doi.org/", "doi:"] {
        if let Some(rest) = v.strip_prefix(prefix) {
            v = rest.to_owned();
            break;
        }
    }
    let (prefix, suffix) = v.strip_prefix("10.")?.split_once('/')?;
    if !(4..=9).contains(&prefix.len())
        || !prefix.bytes().all(|b| b.is_ascii_digit())
        || suffix.is_empty()
        || v.len() > 300
        || v.chars()
            .any(|c| c.is_control() || c.is_whitespace() || "<>".contains(c))
    {
        None
    } else {
        Some(v)
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Paper {
    pub id: String,
    pub doi: Option<String>,
    pub title: String,
    pub year: Option<u16>,
    pub authors: Vec<String>,
    pub oa_url: Option<String>,
    pub raw: Value,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct Search {
    pub provider: String,
    pub query: String,
    pub retrieved_unix: u64,
    pub papers: Vec<Paper>,
}
pub struct Credentials<'a> {
    pub contact: Option<&'a str>,
    pub openalex_key: Option<&'a str>,
    pub semantic_key: Option<&'a str>,
}

async fn bytes(request: RequestBuilder) -> Result<Vec<u8>> {
    let mut response = request.send().await.map_err(|cause| {
        proxy_transport_error(&cause)
            .unwrap_or_else(|| error("discovery_transport", "Literature service was unreachable."))
    })?;
    if let Some(error) = proxy_response_error(&response) {
        return Err(error);
    }
    if !response.status().is_success() {
        return Err(error(
            match response.status().as_u16() {
                401 | 403 => "discovery_auth",
                404 => "discovery_not_found",
                429 => "rate_limited",
                _ => "discovery_http",
            },
            &format!(
                "Literature service returned HTTP {}.",
                response.status().as_u16()
            ),
        ));
    }
    let mut buf = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| malformed())? {
        if buf.len() + chunk.len() > MAX_BODY {
            return Err(error(
                "response_limit",
                "Literature response exceeds 2 MiB.",
            ));
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

async fn json_body(request: RequestBuilder) -> Result<Value> {
    serde_json::from_slice(&bytes(request).await?).map_err(|_| malformed())
}
fn rows<'a>(value: &'a Value, path: &str) -> Result<&'a Vec<Value>> {
    value
        .pointer(path)
        .and_then(Value::as_array)
        .ok_or_else(malformed)
}
fn string(v: &Value, path: &str) -> Option<String> {
    v.pointer(path)?
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}
fn year(v: &Value, path: &str) -> Option<u16> {
    let v = v.pointer(path)?;
    if let Some(n) = v.as_u64() {
        return u16::try_from(n).ok().filter(|n| (1000..=9999).contains(n));
    }
    v.as_str()?
        .get(..4)?
        .parse::<u16>()
        .ok()
        .filter(|n| (1000..=9999).contains(n))
}
fn authors(v: &Value, path: &str, field: &str) -> Vec<String> {
    v.pointer(path)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|a| string(a, field))
        .collect()
}
fn crossref_names(v: &Value, path: &str) -> Vec<String> {
    v.pointer(path)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|a| {
            let family = string(a, "/family").or_else(|| string(a, "/name"))?;
            Some(if let Some(given) = string(a, "/given") {
                format!("{family}, {given}")
            } else {
                family
            })
        })
        .collect()
}

fn from_json(provider: &str, v: &Value) -> Result<Paper> {
    let (id, d, t, y, n, oa) = match provider {
        "crossref" => (
            string(v, "/DOI"),
            string(v, "/DOI"),
            string(v, "/title/0"),
            year(v, "/issued/date-parts/0/0"),
            crossref_names(v, "/author"),
            None,
        ),
        "openalex" => (
            string(v, "/id"),
            string(v, "/doi"),
            string(v, "/display_name"),
            year(v, "/publication_year"),
            authors(v, "/authorships", "/author/display_name"),
            string(v, "/open_access/oa_url"),
        ),
        "semantic-scholar" => (
            string(v, "/paperId"),
            string(v, "/externalIds/DOI"),
            string(v, "/title"),
            year(v, "/year"),
            authors(v, "/authors", "/name"),
            string(v, "/openAccessPdf/url"),
        ),
        "europe-pmc" => (
            string(v, "/source")
                .zip(string(v, "/id"))
                .map(|(s, id)| format!("{s}:{id}")),
            string(v, "/doi"),
            string(v, "/title"),
            year(v, "/pubYear"),
            authors(v, "/authorList/author", "/fullName"),
            None,
        ),
        "pubmed" => (
            string(v, "/uid"),
            v["articleids"]
                .as_array()
                .and_then(|a| a.iter().find(|id| id["idtype"] == "doi"))
                .and_then(|id| string(id, "/value")),
            string(v, "/title"),
            year(v, "/pubdate"),
            authors(v, "/authors", "/name"),
            None,
        ),
        "unpaywall" => (
            string(v, "/doi"),
            string(v, "/doi"),
            string(v, "/title"),
            year(v, "/year"),
            crossref_names(v, "/z_authors"),
            string(v, "/best_oa_location/url"),
        ),
        _ => return Err(malformed()),
    };
    Ok(Paper {
        id: id.ok_or_else(malformed)?,
        doi: d.and_then(|v| doi(&v)),
        title: t.ok_or_else(malformed)?,
        year: y,
        authors: n,
        oa_url: oa.filter(|s| s.starts_with("https://") || s.starts_with("http://")),
        raw: v.clone(),
    })
}

#[derive(Deserialize, Serialize)]
struct AtomAuthor {
    name: String,
}
#[derive(Deserialize, Serialize)]
struct AtomEntry {
    id: String,
    title: String,
    published: String,
    doi: Option<String>,
    #[serde(default)]
    author: Vec<AtomAuthor>,
}
#[derive(Deserialize)]
struct AtomFeed {
    #[serde(default)]
    entry: Vec<AtomEntry>,
}
fn atom(data: &[u8]) -> Result<Vec<Paper>> {
    let feed: AtomFeed = quick_xml::de::from_reader(data).map_err(|_| malformed())?;
    feed.entry
        .into_iter()
        .map(|e| {
            let raw = serde_json::to_value(&e).map_err(|_| malformed())?;
            Ok(Paper {
                id: e.id,
                doi: e.doi.and_then(|v| doi(&v)),
                title: e.title.split_whitespace().collect::<Vec<_>>().join(" "),
                year: e.published.get(..4).and_then(|s| s.parse().ok()),
                authors: e.author.into_iter().map(|a| a.name).collect(),
                oa_url: None,
                raw,
            })
        })
        .collect()
}

/// Resolve a literature query and commit its exact records to the selected project.
pub async fn search_and_publish(
    store: &athena_storage::DesktopStore,
    project: &str,
    provider: &str,
    query: &str,
    limit: usize,
    credentials: Credentials<'_>,
) -> Result<(athena_storage::publication::Receipt, Search)> {
    search_and_publish_checked(store, project, provider, query, limit, credentials, || {
        Ok(())
    })
    .await
}

/// Publish the fetched metadata only while the initiating command still permits the operation.
pub async fn search_and_publish_checked(
    store: &athena_storage::DesktopStore,
    project: &str,
    provider: &str,
    query: &str,
    limit: usize,
    credentials: Credentials<'_>,
    before_commit: impl FnOnce() -> Result<()>,
) -> Result<(athena_storage::publication::Receipt, Search)> {
    store.require_project(project)?;
    let data = search(provider, query, limit, credentials).await?;
    let bytes = serde_json::to_vec(&data).map_err(|_| malformed())?;
    let name = format!("discovery-{provider}.json");
    let edition = athena_storage::publication::Publication {
        name: &name,
        media_type: "application/json",
        bytes: &bytes,
    };
    let [receipt] = store
        .publish_bundle_checked(project, None, &[edition], before_commit)?
        .try_into()
        .map_err(|_| malformed())?;
    Ok((receipt, data))
}

pub async fn search(
    provider: &str,
    term: &str,
    limit: usize,
    creds: Credentials<'_>,
) -> Result<Search> {
    let term = term.trim();
    if term.is_empty()
        || term.len() > 500
        || term.chars().any(char::is_control)
        || !(1..=20).contains(&limit)
    {
        return Err(error(
            "invalid_search",
            "Enter a query of 1 to 500 bytes and a limit of 1 to 20.",
        ));
    }
    let client = client()?;
    let count = limit.to_string();
    let (response, path) = match provider {
        "crossref" => {
            let req = client
                .get("https://api.crossref.org/works")
                .query(&[("query.bibliographic", term), ("rows", &count)]);
            (json_body(req).await?, "/message/items")
        }
        "openalex" => {
            let mut req = client
                .get("https://api.openalex.org/works")
                .query(&[("search", term), ("per_page", &count)]);
            if let Some(key) = creds.openalex_key {
                req = req.query(&[("api_key", key)]);
            }
            (json_body(req).await?, "/results")
        }
        "semantic-scholar" => {
            let mut req = client
                .get("https://api.semanticscholar.org/graph/v1/paper/search")
                .query(&[
                    ("query", term),
                    ("limit", &count),
                    (
                        "fields",
                        "title,year,authors,externalIds,openAccessPdf,referenceCount,citationCount",
                    ),
                ]);
            if let Some(key) = creds.semantic_key {
                req = req.header("x-api-key", key);
            }
            (json_body(req).await?, "/data")
        }
        "europe-pmc" => (
            json_body(
                client
                    .get("https://www.ebi.ac.uk/europepmc/webservices/rest/search")
                    .query(&[
                        ("query", term),
                        ("format", "json"),
                        ("resultType", "core"),
                        ("pageSize", &count),
                    ]),
            )
            .await?,
            "/resultList/result",
        ),
        "unpaywall" => {
            let id =
                doi(term).ok_or_else(|| error("invalid_doi", "Unpaywall resolves a known DOI."))?;
            let contact = creds
                .contact
                .filter(|s| {
                    s.contains('@') && s.len() <= 254 && !s.chars().any(char::is_whitespace)
                })
                .ok_or_else(|| {
                    error(
                        "contact_required",
                        "A contact email is required for the Unpaywall lookup.",
                    )
                })?;
            let mut url =
                reqwest::Url::parse("https://api.unpaywall.org/v2/").map_err(|_| malformed())?;
            url.path_segments_mut()
                .map_err(|_| malformed())?
                .pop_if_empty()
                .push(&id);
            let raw = json_body(client.get(url).query(&[("email", contact)])).await?;
            if raw["doi"].as_str().and_then(doi).as_deref() != Some(&id) {
                return Err(malformed());
            }
            (json!([raw]), "")
        }
        "pubmed" => {
            let found = json_body(
                client
                    .get("https://eutils.ncbi.nlm.nih.gov/entrez/eutils/esearch.fcgi")
                    .query(&[
                        ("db", "pubmed"),
                        ("retmode", "json"),
                        ("retmax", &count),
                        ("term", term),
                        ("tool", "athena"),
                    ]),
            )
            .await?;
            let ids: Vec<&str> = rows(&found, "/esearchresult/idlist")?
                .iter()
                .take(limit)
                .map(|v| {
                    v.as_str()
                        .filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
                        .ok_or_else(malformed)
                })
                .collect::<Result<_>>()?;
            if ids.is_empty() {
                (json!([]), "")
            } else {
                tokio::time::sleep(Duration::from_millis(400)).await;
                let data = json_body(
                    client
                        .get("https://eutils.ncbi.nlm.nih.gov/entrez/eutils/esummary.fcgi")
                        .query(&[
                            ("db", "pubmed"),
                            ("retmode", "json"),
                            ("id", &ids.join(",")),
                            ("tool", "athena"),
                        ]),
                )
                .await?;
                let mut records = Vec::new();
                for id in ids {
                    let rec = &data["result"][id];
                    if rec["uid"] != id {
                        return Err(malformed());
                    }
                    records.push(rec.clone());
                }
                (Value::Array(records), "")
            }
        }
        "arxiv" => {
            let data = bytes(client.get("https://export.arxiv.org/api/query").query(&[
                ("search_query", format!("all:{term}")),
                ("max_results", count),
            ]))
            .await?;
            return Ok(batch(
                provider,
                term,
                atom(&data)?.into_iter().take(limit).collect(),
            ));
        }
        _ => return Err(error("unknown_source", "Unknown literature source.")),
    };
    let records = rows(&response, path)?
        .iter()
        .take(limit)
        .map(|v| from_json(provider, v))
        .collect::<Result<Vec<_>>>()?;
    Ok(batch(provider, term, records))
}

/// Look up one registered DOI at the fixed Crossref origin. No URLs returned
/// in metadata are fetched, and a transport failure cannot become a 404.
pub(crate) async fn registered_work(id: &str) -> Result<Option<Paper>> {
    let mut url =
        reqwest::Url::parse("https://api.crossref.org/works/").map_err(|_| malformed())?;
    url.path_segments_mut()
        .map_err(|_| malformed())?
        .pop_if_empty()
        .push(id);
    let response = match json_body(client()?.get(url)).await {
        Ok(response) => response,
        Err(err) if err.code == "discovery_not_found" => return Ok(None),
        Err(err) => return Err(err),
    };
    let paper = from_json("crossref", &response["message"])?;
    if paper.doi.as_deref() != Some(id) {
        return Err(malformed());
    }
    Ok(Some(paper))
}
fn batch(provider: &str, term: &str, papers: Vec<Paper>) -> Search {
    Search {
        provider: provider.into(),
        query: term.into(),
        retrieved_unix: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
        papers,
    }
}

// Treat bibliographic fields as literal text, including characters meaningful to TeX.
pub fn tex_text(s: &str) -> String {
    let mut out = String::new();
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\textbackslash{}"),
            '{' | '}' | '&' | '$' | '%' | '#' | '_' => {
                out.push('\\');
                out.push(ch)
            }
            '^' => out.push_str("\\textasciicircum{}"),
            '~' => out.push_str("\\textasciitilde{}"),
            '\u{200b}' | '\u{feff}' => (),
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

pub fn bibliography(searches: &[Search]) -> String {
    let mut records = BTreeMap::new();
    for batch in searches {
        for p in &batch.papers {
            let key = p
                .doi
                .clone()
                .unwrap_or_else(|| format!("{}:{}", batch.provider, p.id));
            records.entry(key).or_insert(p);
        }
    }
    let mut text = String::new();
    for (i, p) in records.into_values().enumerate() {
        text.push_str(&format!(
            "@misc{{athena{},\n  title = {{{}}}",
            i + 1,
            tex_text(&p.title)
        ));
        if !p.authors.is_empty() {
            text.push_str(&format!(
                ",\n  author = {{{}}}",
                p.authors
                    .iter()
                    .map(|a| tex_text(a))
                    .collect::<Vec<_>>()
                    .join(" and ")
            ))
        }
        if let Some(y) = p.year {
            text.push_str(&format!(",\n  year = {{{y}}}"))
        }
        if let Some(d) = &p.doi {
            text.push_str(&format!(",\n  doi = {{{}}}", tex_text(d)))
        }
        text.push_str("\n}\n\n");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn provider_records_keep_stable_ids_and_provenance() {
        let cases = [
            (
                "crossref",
                json!({"DOI":"10.1000/AbC","title":["Example"],"issued":{"date-parts":[[2024]]}}),
            ),
            (
                "openalex",
                json!({"id":"W1","doi":"https://doi.org/10.1000/abc","display_name":"Example","publication_year":2024}),
            ),
            (
                "semantic-scholar",
                json!({"paperId":"A","externalIds":{"DOI":"10.1000/ABC"},"title":"Example","year":2024}),
            ),
            (
                "europe-pmc",
                json!({"id":"1","source":"MED","doi":"10.1000/abc","title":"Example","pubYear":"2024"}),
            ),
            (
                "pubmed",
                json!({"uid":"1","articleids":[{"idtype":"doi","value":"10.1000/abc"}],"title":"Example","pubdate":"2024 Jan"}),
            ),
            (
                "unpaywall",
                json!({"doi":"10.1000/abc","title":"Example","year":2024,"best_oa_location":{"url":"https://example.org/full"}}),
            ),
        ];
        let mut stored = Vec::new();
        for (provider, wire) in cases {
            let p = from_json(provider, &wire).unwrap();
            assert_eq!(p.raw, wire);
            assert_eq!(p.doi.as_deref(), Some("10.1000/abc"));
            assert_eq!(p.year, Some(2024));
            stored.push(batch(provider, "example", vec![p]));
        }
        assert_eq!(bibliography(&stored).matches("@misc{").count(), 1);
        assert!(doi("10.1/invalid").is_none());
        assert!(doi("10.1000/with spaces").is_none());
        assert!(from_json("openalex", &json!({"doi":"10.1000/abc"})).is_err());
        let xml=br#"<feed xmlns="http://www.w3.org/2005/Atom" xmlns:arxiv="http://arxiv.org/schemas/atom"><entry><id>arxiv:test-v2</id><published>2024-01-01</published><title>A &amp; B</title><arxiv:doi>10.1000/ABC</arxiv:doi><author><name>Jane Doe</name></author></entry></feed>"#;
        let p = atom(xml).unwrap().remove(0);
        assert_eq!(p.doi.as_deref(), Some("10.1000/abc"));
        assert_eq!(p.authors, ["Jane Doe"]);
        assert_eq!(tex_text(&p.title), "A \\& B");
    }
}
