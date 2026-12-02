//! Adapters for the metadata returned by the bounded discovery clients.
use super::{invalid, Result};
use crate::{
    discovery::{self, Paper},
    literature_pdf,
};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Provider {
    Crossref,
    OpenAlex,
    Pubmed,
    SemanticScholar,
    EuropePmc,
    Unpaywall,
    Arxiv,
}

pub struct Adapter {
    pub name: &'static str,
    pub endpoint: &'static str,
    pub doi_lookup: bool,
}

impl Provider {
    pub const ALL: [Self; 7] = [
        Self::Crossref,
        Self::OpenAlex,
        Self::Pubmed,
        Self::SemanticScholar,
        Self::EuropePmc,
        Self::Unpaywall,
        Self::Arxiv,
    ];

    pub fn adapter(self) -> Adapter {
        use Provider::*;
        let (name, endpoint) = match self {
            Crossref => ("crossref", "https://api.crossref.org/works"),
            OpenAlex => ("openalex", "https://api.openalex.org/works"),
            Pubmed => (
                "pubmed",
                "https://eutils.ncbi.nlm.nih.gov/entrez/eutils/esearch.fcgi",
            ),
            SemanticScholar => (
                "semantic-scholar",
                "https://api.semanticscholar.org/graph/v1/paper/search",
            ),
            EuropePmc => (
                "europe-pmc",
                "https://www.ebi.ac.uk/europepmc/webservices/rest/search",
            ),
            Unpaywall => ("unpaywall", "https://api.unpaywall.org/v2/"),
            Arxiv => ("arxiv", "https://export.arxiv.org/api/query"),
        };
        Adapter {
            name,
            endpoint,
            doi_lookup: self == Unpaywall,
        }
    }

    pub fn parse(name: &str) -> Result<Self> {
        Self::ALL
            .into_iter()
            .find(|p| p.adapter().name == name)
            .ok_or_else(|| {
                athena_core::EngineError::new("unknown_source", "Unknown literature source.")
            })
    }

    pub fn normalize_query(self, term: &str) -> Result<String> {
        let term = term.trim();
        if term.is_empty() || term.len() > 500 || term.chars().any(char::is_control) {
            return Err(athena_core::EngineError::new(
                "invalid_search",
                "Enter a query of 1 to 500 bytes.",
            ));
        }
        if self == Self::Unpaywall {
            return discovery::doi(term).ok_or_else(|| {
                athena_core::EngineError::new("invalid_doi", "Unpaywall resolves a known DOI.")
            });
        }
        Ok(term.to_owned())
    }

    /// Parse a single JSON record, or the stored JSON form of an arXiv Atom entry.
    pub fn parse_record(self, raw: &Value) -> Result<Paper> {
        let mut paper = discovery::from_json(self.adapter().name, raw)?;
        paper.title = paper.title.split_whitespace().collect::<Vec<_>>().join(" ");
        Ok(paper)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    Open,
    Restricted,
    MetadataOnly,
}

pub(super) fn access(provider: Provider, paper: &Paper) -> Access {
    use Provider::*;
    let raw = &paper.raw;
    let open = match provider {
        OpenAlex => raw.pointer("/open_access/is_oa").and_then(Value::as_bool),
        SemanticScholar => raw["isOpenAccess"].as_bool(),
        EuropePmc => match raw["isOpenAccess"].as_str() {
            Some("Y") => Some(true),
            Some("N") => Some(false),
            _ => None,
        },
        Unpaywall => raw["is_oa"].as_bool(),
        Arxiv => arxiv_id(&paper.id).map(|_| true),
        _ => None,
    };
    match open {
        Some(true) => Access::Open,
        Some(false) => Access::Restricted,
        None => Access::MetadataOnly,
    }
}

fn strip_origin<'a>(value: &'a str, prefixes: &[&str]) -> &'a str {
    prefixes
        .iter()
        .find_map(|prefix| value.strip_prefix(prefix))
        .unwrap_or(value)
        .trim()
}

fn accession(value: &str, max: usize) -> Option<String> {
    if value.len() > max || !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let digits = value.trim_start_matches('0');
    (!digits.is_empty()).then(|| digits.into())
}

pub fn pmid(value: &str) -> Option<String> {
    let value = value.trim().to_ascii_lowercase();
    accession(
        strip_origin(
            &value,
            &[
                "pmid:",
                "https://pubmed.ncbi.nlm.nih.gov/",
                "http://pubmed.ncbi.nlm.nih.gov/",
                "https://www.ncbi.nlm.nih.gov/pubmed/",
                "http://www.ncbi.nlm.nih.gov/pubmed/",
            ],
        )
        .trim_end_matches('/'),
        10,
    )
}

pub fn pmcid(value: &str) -> Option<String> {
    let value = value.trim().to_ascii_lowercase();
    let value = strip_origin(
        &value,
        &[
            "pmcid:",
            "https://pmc.ncbi.nlm.nih.gov/articles/",
            "https://www.ncbi.nlm.nih.gov/pmc/articles/",
            "http://www.ncbi.nlm.nih.gov/pmc/articles/",
        ],
    );
    Some(format!(
        "PMC{}",
        accession(value.trim_end_matches('/').strip_prefix("pmc")?, 12)?
    ))
}

/// Version-independent work identity. The origin retains the exact version.
pub fn arxiv_id(value: &str) -> Option<String> {
    let value = value.trim().to_ascii_lowercase();
    let id = strip_origin(
        &value,
        &[
            "arxiv:",
            "https://arxiv.org/abs/",
            "http://arxiv.org/abs/",
            "https://arxiv.org/pdf/",
            "http://arxiv.org/pdf/",
        ],
    );
    let id = id.strip_suffix(".pdf").unwrap_or(id);
    if !literature_pdf::arxiv_identifier(id) {
        return None;
    }
    let base = if let Some((base, version)) = id
        .rsplit_once('v')
        .filter(|(_, v)| v.bytes().all(|b| b.is_ascii_digit()))
    {
        if version.starts_with('0') {
            return None;
        }
        base
    } else {
        id
    };
    Some(base.to_owned())
}

pub(super) fn local_id(provider: Provider, id: &str) -> String {
    let id = if provider == Provider::OpenAlex {
        strip_origin(id, &["https://openalex.org/", "http://openalex.org/"])
    } else {
        id
    };
    format!("{}:{id}", provider.adapter().name)
}

pub(super) fn aliases(provider: Provider, paper: &Paper) -> Result<BTreeSet<String>> {
    let mut keys = BTreeSet::from([local_id(provider, &paper.id)]);
    let mut add = |prefix, value: Option<String>| {
        if let Some(id) = value {
            keys.insert(format!("{prefix}:{id}"));
        }
    };
    let raw = &paper.raw;
    add("doi", paper.doi.clone());
    match provider {
        Provider::Pubmed => {
            add(
                "pmid",
                Some(pmid(&paper.id).ok_or_else(|| invalid("Invalid PubMed UID."))?),
            );
            for id in raw["articleids"].as_array().into_iter().flatten() {
                if let Some(v) = id["value"].as_str() {
                    match id["idtype"].as_str() {
                        Some("pmc" | "pmcid") => add("pmcid", pmcid(v)),
                        Some("pubmed") => add("pmid", pmid(v)),
                        Some("doi") => add("doi", discovery::doi(v)),
                        _ => (),
                    }
                }
            }
        }
        Provider::EuropePmc => {
            if raw["source"] == "MED" {
                add("pmid", raw["id"].as_str().and_then(pmid));
            }
            add("pmid", raw["pmid"].as_str().and_then(pmid));
            add("pmcid", raw["pmcid"].as_str().and_then(pmcid));
            if raw["source"] == "PMC" {
                add("pmcid", raw["id"].as_str().and_then(pmcid));
            }
        }
        Provider::OpenAlex => {
            add(
                "doi",
                raw.pointer("/ids/doi")
                    .and_then(Value::as_str)
                    .and_then(discovery::doi),
            );
            add(
                "pmid",
                raw.pointer("/ids/pmid")
                    .and_then(Value::as_str)
                    .and_then(pmid),
            );
            add(
                "pmcid",
                raw.pointer("/ids/pmcid")
                    .and_then(Value::as_str)
                    .and_then(pmcid),
            );
        }
        Provider::SemanticScholar => {
            add(
                "pmid",
                raw.pointer("/externalIds/PubMed")
                    .and_then(Value::as_str)
                    .and_then(pmid),
            );
            if let Some(v) = raw
                .pointer("/externalIds/PubMedCentral")
                .and_then(Value::as_str)
            {
                add(
                    "pmcid",
                    pmcid(v).or_else(|| accession(v, 12).map(|n| format!("PMC{n}"))),
                );
            }
            add(
                "arxiv",
                raw.pointer("/externalIds/ArXiv")
                    .and_then(Value::as_str)
                    .and_then(arxiv_id),
            );
        }
        Provider::Arxiv => {
            // Use a distinct namespace for the provider's original (possibly versioned) ID.
            let canonical =
                arxiv_id(&paper.id).ok_or_else(|| invalid("Invalid arXiv identifier."))?;
            keys.remove(&local_id(provider, &paper.id));
            keys.insert(format!("arxiv:{canonical}"));
        }
        _ => (),
    }
    Ok(keys)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accessions_and_versions() {
        assert_eq!(pmid("PMID: 00012").as_deref(), Some("12"));
        assert_eq!(
            pmcid("https://pmc.ncbi.nlm.nih.gov/articles/pmc003/").as_deref(),
            Some("PMC3")
        );
        assert_eq!(
            arxiv_id("arXiv:hep-th/9901001v3").as_deref(),
            Some("hep-th/9901001")
        );
        assert_eq!(
            arxiv_id("https://arxiv.org/pdf/2405.01234v2.pdf").as_deref(),
            Some("2405.01234")
        );
        for v in ["12?x", "-12", "0", "PMID:abc"] {
            assert!(pmid(v).is_none());
        }
        for v in ["123", "PMC", "PMC0", "PMC1?q"] {
            assert!(pmcid(v).is_none());
        }
        for v in [
            "2405.01234v0",
            "https://elsewhere/abs/2405.01234",
            "../9901001",
        ] {
            assert!(arxiv_id(v).is_none());
        }
    }
}
