//! Download a single public PDF identified by an immutable provider record.
use crate::discovery::Paper;
use athena_core::{network::NetworkPolicy, EngineError};
use athena_providers::network::{
    build_client_builder, proxy_response_error, proxy_transport_error,
};
use athena_storage::{
    publication::{Publication, Receipt, MAX_PUBLICATION_BYTES},
    DesktopStore,
};
use reqwest::{header, RequestBuilder};
use serde::Serialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    net::{IpAddr, SocketAddr},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

type Result<T> = std::result::Result<T, EngineError>;

pub struct Candidate {
    address: String,
    host: &'static str,
}

impl Candidate {
    pub fn address(&self) -> &str {
        &self.address
    }
}

fn digits(s: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit())
}

pub fn arxiv_identifier(id: &str) -> bool {
    let base = id
        .rsplit_once('v')
        .filter(|(_, v)| digits(v, 1, 6))
        .map_or(id, |(s, _)| s);
    if let Some((date, number)) = base.split_once('.') {
        if digits(date, 4, 4) && digits(number, 4, 5) {
            return true;
        }
    }
    base.split_once('/').is_some_and(|(archive, number)| {
        !archive.is_empty()
            && archive.len() <= 48
            && archive
                .bytes()
                .all(|c| c.is_ascii_alphabetic() || b".-".contains(&c))
            && !matches!(archive, "." | "..")
            && digits(number, 7, 7)
    })
}

pub fn candidate(provider: &str, paper: &Paper) -> Option<Candidate> {
    match provider {
        "arxiv" => {
            let id = paper
                .id
                .strip_prefix("https://arxiv.org/abs/")
                .or_else(|| paper.id.strip_prefix("http://arxiv.org/abs/"))?;
            // An unversioned abstract can resolve to a later revision.
            let (_, version) = id.rsplit_once('v')?;
            (arxiv_identifier(id) && digits(version, 1, 6) && !version.starts_with('0')).then(
                || Candidate {
                    host: "arxiv.org",
                    address: format!("https://arxiv.org/pdf/{id}"),
                },
            )
        }
        "europe-pmc" if paper.raw["isOpenAccess"] == "Y" => {
            let pmc = paper.raw["pmcid"].as_str()?;
            if !digits(pmc.strip_prefix("PMC")?, 1, 12) {
                return None;
            }
            let records = paper
                .raw
                .pointer("/fullTextUrlList/fullTextUrl")?
                .as_array()?;
            for r in records {
                if r["documentStyle"] != "pdf" || r["availabilityCode"] != "OA" {
                    continue;
                }
                let Some(url) = r["url"].as_str() else {
                    continue;
                };
                if url == format!("https://europepmc.org/articles/{pmc}?pdf=render") {
                    return Some(Candidate {
                        address: url.into(),
                        host: "europepmc.org",
                    });
                }
                let prefix = format!("https://pmc.ncbi.nlm.nih.gov/articles/{pmc}/pdf/");
                if let Some(file) = url.strip_prefix(&prefix) {
                    if file.len() <= 180
                        && file.ends_with(".pdf")
                        && !file.starts_with('.')
                        && file
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                    {
                        return Some(Candidate {
                            address: url.into(),
                            host: "pmc.ncbi.nlm.nih.gov",
                        });
                    }
                }
            }
            None
        }
        _ => None,
    }
}

fn public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !matches!(a, 0 | 10 | 127 | 224..=255)
                && !matches!(
                    (a, b),
                    (100, 64..=127) | (169, 254) | (172, 16..=31) | (192, 168) | (198, 18..=19)
                )
                && !matches!(
                    (a, b, c),
                    (192, 0, 0 | 2) | (192, 88, 99) | (198, 51, 100) | (203, 0, 113)
                )
        }
        IpAddr::V6(ip) => {
            let [a, b, ..] = ip.segments();
            (0x2000..0x4000).contains(&a)
                && a != 0x2002
                && !(a == 0x2001 && (b <= 0x01ff || b == 0xdb8))
        }
    }
}

fn unavailable() -> EngineError {
    EngineError::new("pdf_unavailable", "The public PDF service was unreachable.")
}
fn invalid() -> EngineError {
    EngineError::new(
        "invalid_public_pdf",
        "The source did not return a bounded PDF document.",
    )
}
pub struct Download(Vec<u8>);
async fn read_pdf(request: RequestBuilder) -> Result<Download> {
    let mut response = request
        .header(header::ACCEPT, "application/pdf")
        .send()
        .await
        .map_err(|cause| proxy_transport_error(&cause).unwrap_or_else(unavailable))?;
    if let Some(error) = proxy_response_error(&response) {
        return Err(error);
    }
    if response.status() != reqwest::StatusCode::OK {
        return Err(EngineError::new(
            "pdf_http",
            format!(
                "The public PDF service returned HTTP {}.",
                response.status().as_u16()
            ),
        ));
    }
    if !response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|h| h.to_str().ok())
        .and_then(|s| s.split(';').next())
        .is_some_and(|s| s.trim().eq_ignore_ascii_case("application/pdf"))
        || response
            .content_length()
            .is_some_and(|size| size > MAX_PUBLICATION_BYTES as u64)
    {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| invalid())? {
        if chunk.len() > MAX_PUBLICATION_BYTES - bytes.len() {
            return Err(invalid());
        }
        bytes.extend_from_slice(&chunk);
    }
    if !bytes.starts_with(b"%PDF-")
        || !bytes[bytes.len().saturating_sub(1024)..]
            .windows(5)
            .any(|mark| mark == b"%%EOF")
    {
        return Err(invalid());
    }
    Ok(Download(bytes))
}

impl Candidate {
    pub async fn fetch(&self) -> Result<Download> {
        let network = NetworkPolicy::from_env()?;
        let resolved = tokio::time::timeout(
            Duration::from_secs(5),
            tokio::net::lookup_host((self.host, 443)),
        )
        .await
        .map_err(|_| unavailable())?
        .map_err(|_| unavailable())?;
        let addresses = resolved.collect::<Vec<SocketAddr>>();
        if addresses.is_empty() || addresses.iter().any(|a| !public_ip(a.ip())) {
            return Err(unavailable());
        }
        // Direct connections pin this lookup. An opted-in proxy resolves the fixed origin itself.
        let client = build_client_builder(&network)?
            .user_agent("AthenaResearch/0.1 (https://github.com/yanaire/athena)")
            .https_only(true)
            .resolve_to_addrs(self.host, &addresses)
            .connect_timeout(Duration::from_secs(8))
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|_| unavailable())?;
        read_pdf(client.get(&self.address)).await
    }
}

#[derive(Serialize)]
pub struct Saved {
    pub files: Vec<Receipt>,
}

pub fn publish(
    store: &DesktopStore,
    project: &str,
    source: &Receipt,
    index: usize,
    candidate: &Candidate,
    download: &Download,
) -> Result<Saved> {
    let bytes = &download.0[..];
    let (receipt, data) = store.publication(project, &source.name, source.version)?;
    let records: crate::discovery::Search = serde_json::from_slice(&data).map_err(|_| invalid())?;
    if receipt != *source
        || source.media_type != "application/json"
        || source.name != format!("discovery-{}.json", records.provider)
        || records
            .papers
            .get(index)
            .and_then(|p| self::candidate(&records.provider, p))
            .as_ref()
            .map(Candidate::address)
            != Some(candidate.address())
    {
        return Err(EngineError::new(
            "pdf_source_changed",
            "The pinned public reference is no longer available.",
        ));
    }
    let digest = format!("{:x}", Sha256::digest(bytes));
    let report=serde_json::to_vec(&json!({"source":source,"record_index":index,"record_id":records.papers[index].id,
        "retrieved_unix":SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_|invalid())?.as_secs(),"address":candidate.address(),"media_type":"application/pdf","bytes":bytes.len(),"sha256":digest}))
        .map_err(|_|invalid())?;
    let stem = format!(
        "literature-{}-{}-{}",
        records.provider,
        &source.sha256[..12],
        index
    );
    let files = store.publish_bundle(
        project,
        None,
        &[
            Publication {
                name: &format!("{stem}.pdf"),
                media_type: "application/pdf",
                bytes,
            },
            Publication {
                name: &format!("{stem}-source.json"),
                media_type: "application/json",
                bytes: &report,
            },
        ],
    )?;
    Ok(Saved { files })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    fn paper(id: &str, raw: serde_json::Value) -> Paper {
        Paper {
            id: id.into(),
            doi: None,
            title: "Public paper".into(),
            year: None,
            authors: vec![],
            oa_url: None,
            raw,
        }
    }
    #[test]
    fn versioned_origin_or_exact_open_pmc_metadata_required() {
        let p = |id| paper(id, json!({}));
        assert!(candidate("arxiv", &p("http://arxiv.org/abs/2106.15928v2")).is_some());
        for id in [
            "http://arxiv.org/abs/2106.15928",
            "http://arxiv.org.evil/abs/2106.15928v2",
            "https://localhost/abs/2106.15928v2",
            "https://arxiv.org/abs/../2106159v1",
            "https://arxiv.org/abs/2106.15928v2?redirect=1",
        ] {
            assert!(candidate("arxiv", &p(id)).is_none());
        }
        let url = "https://pmc.ncbi.nlm.nih.gov/articles/PMC123/pdf/full.pdf";
        let mut p = paper(
            "MED:1",
            json!({"pmcid":"PMC123","isOpenAccess":"Y","fullTextUrlList":{"fullTextUrl":[{"documentStyle":"pdf","availabilityCode":"OA","url":url}]}}),
        );
        assert_eq!(candidate("europe-pmc", &p).unwrap().address(), url);
        for location in [
            "https://pmc.ncbi.nlm.nih.gov/articles/PMC456/pdf/full.pdf",
            "https://pmc.ncbi.nlm.nih.gov/articles/PMC123/pdf/../../file.pdf",
            "http://127.0.0.1/file.pdf",
        ] {
            p.raw["fullTextUrlList"]["fullTextUrl"][0]["url"] = json!(location);
            assert!(candidate("europe-pmc", &p).is_none());
        }
        p.raw["fullTextUrlList"]["fullTextUrl"][0]["url"] = json!(url);
        p.raw["isOpenAccess"] = json!("N");
        assert!(candidate("europe-pmc", &p).is_none());
        for ip in [
            "127.0.0.1",
            "169.254.169.254",
            "100.64.0.1",
            "198.18.0.1",
            "::1",
            "::ffff:127.0.0.1",
            "2001:db8::1",
        ] {
            assert!(!public_ip(ip.parse().unwrap()));
        }
    }

    async fn fixture(header: &str, body: &[u8]) -> Result<Download> {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let response = [header.as_bytes(), b"\r\nConnection: close\r\n\r\n", body].concat();
        let worker = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 4096];
            let _ = stream.read(&mut request).unwrap();
            let _ = stream.write_all(&response);
        });
        let client = athena_providers::network::build_client_with_timeout(
            &NetworkPolicy::default(),
            Duration::from_secs(2),
        )
        .unwrap();
        let result = read_pdf(client.get(format!("http://{address}/test.pdf"))).await;
        worker.join().unwrap();
        result
    }
    #[tokio::test]
    async fn wire_body_is_bounded_and_validated_before_atomic_project_publication() {
        let valid = b"%PDF-1.4\nfixture\n%%EOF\n";
        let ok = "HTTP/1.1 200 OK\r\nContent-Type: application/pdf";
        let download = fixture(ok, valid).await.unwrap();
        for (headers, body) in [
            (
                "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1/",
                valid.as_slice(),
            ),
            (
                "HTTP/1.1 200 OK\r\nContent-Type: text/html",
                valid.as_slice(),
            ),
            (
                "HTTP/1.1 200 OK\r\nContent-Type: application/pdf\r\nContent-Length: 8388609",
                b"".as_slice(),
            ),
            (ok, b"<html>".as_slice()),
            (ok, b"%PDF-1.7 truncated".as_slice()),
        ] {
            assert!(fixture(headers, body).await.is_err());
        }
        assert!(fixture(ok, &vec![0; MAX_PUBLICATION_BYTES + 1])
            .await
            .is_err());
        let tmp = tempfile::tempdir().unwrap();
        let store = DesktopStore::open(&tmp.path().join("private/store.db"), None).unwrap();
        store.create_project("study", "Study").unwrap();
        let p = paper("https://arxiv.org/abs/2106.15928v2", json!({}));
        let target = candidate("arxiv", &p).unwrap();
        let body = serde_json::to_vec(&crate::discovery::Search {
            provider: "arxiv".into(),
            query: "fixture".into(),
            retrieved_unix: 0,
            papers: vec![p],
        })
        .unwrap();
        let source = store
            .publish(
                "study",
                "discovery-arxiv.json",
                "application/json",
                None,
                &body,
            )
            .unwrap();
        assert!(publish(&store, "study", &source, 1, &target, &download).is_err());
        let results = publish(&store, "study", &source, 0, &target, &download).unwrap();
        let (pdf, data) = store
            .publication("study", &results.files[0].name, 1)
            .unwrap();
        assert_eq!(&data, valid);
        assert_eq!(pdf, results.files[0]);
        let (_, data) = store
            .publication("study", &results.files[1].name, 1)
            .unwrap();
        let report: serde_json::Value = serde_json::from_slice(&data).unwrap();
        assert_eq!(report["sha256"], pdf.sha256);
        assert_eq!(report["source"]["sha256"], source.sha256);
    }
}
