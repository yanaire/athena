//! Research intelligence over immutable project discovery editions. Identifier matches
//! identify works. Only reviewed text spans can contribute to a claim assessment.
mod evidence;
mod graph;
pub mod live;
mod provider;
pub use evidence::{
    Claim, ClaimStatus, Document, EvidenceGraph, EvidenceSpan, Finding, Review, ReviewRow,
    SpanSelection, TextSource,
};
pub use graph::{CitationEdge, CitationGraph, Direction, RelatedPaper};
pub use provider::{arxiv_id, pmcid, pmid, Access, Adapter, Provider};

use crate::{
    citations::{field_agreement, FieldAgreement},
    discovery::{Paper, Search},
};
use athena_core::EngineError;
use athena_storage::{publication::Receipt, DesktopStore};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

type Result<T> = std::result::Result<T, EngineError>;
fn invalid(message: &'static str) -> EngineError {
    EngineError::new("invalid_research_evidence", message)
}
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// Record locator within a digest-verified discovery edition.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Origin {
    pub provider: Provider,
    pub version: u64,
    pub index: usize,
    pub edition_sha256: String,
}

#[derive(Debug, Serialize)]
pub struct SourceRecord {
    pub edition: Receipt,
    pub query: String,
    pub retrieved_unix: u64,
    pub record_sha256: String,
    pub metadata: Paper,
    pub access: Access,
    pub identifiers: BTreeSet<String>,
}

#[derive(Debug, Serialize)]
pub struct UnifiedPaper {
    pub id: String,
    pub identifiers: BTreeSet<String>,
    pub title: String,
    pub year: Option<u16>,
    pub authors: Vec<String>,
    /// Availability across versions. Evidence eligibility is evaluated per origin.
    pub access: Access,
    pub origins: BTreeSet<Origin>,
}

#[derive(Debug)]
pub struct Library {
    project: String,
    records: BTreeMap<Origin, SourceRecord>,
    papers: BTreeMap<String, UnifiedPaper>,
    aliases: BTreeMap<String, String>,
}

impl Library {
    /// Re-open exact editions in the authenticated project. Parse the raw provider
    /// record so that derived fields in older discovery formats are not authoritative.
    pub fn load(store: &DesktopStore, project: &str, editions: &[Receipt]) -> Result<Self> {
        store.require_project(project)?;
        let mut records = BTreeMap::new();
        for pin in editions {
            let (receipt, bytes) = store.publication(project, &pin.name, pin.version)?;
            if receipt != *pin || receipt.media_type != "application/json" {
                return Err(invalid("Discovery receipt mismatch."));
            }
            let batch: Search = serde_json::from_slice(&bytes)
                .map_err(|_| invalid("Malformed discovery edition."))?;
            let provider = Provider::parse(&batch.provider)?;
            if receipt.name != format!("discovery-{}.json", batch.provider)
                || batch.papers.len() > 20
            {
                return Err(invalid("Unexpected discovery edition."));
            }
            for (index, saved) in batch.papers.into_iter().enumerate() {
                let metadata = provider.parse_record(&saved.raw)?;
                if metadata.id != saved.id {
                    return Err(invalid("Record locator disagrees with its provider ID."));
                }
                let key = Origin {
                    provider,
                    version: receipt.version,
                    index,
                    edition_sha256: receipt.sha256.clone(),
                };
                let record_sha256 = digest(
                    &serde_json::to_vec(&saved.raw)
                        .map_err(|_| invalid("Malformed provider record."))?,
                );
                let access = provider::access(provider, &metadata);
                let identifiers = provider::aliases(provider, &metadata)?;
                records.insert(
                    key,
                    SourceRecord {
                        edition: receipt.clone(),
                        query: batch.query.clone(),
                        retrieved_unix: batch.retrieved_unix,
                        record_sha256,
                        metadata,
                        access,
                        identifiers,
                    },
                );
            }
        }
        let mut library = Self {
            project: project.into(),
            records,
            papers: BTreeMap::new(),
            aliases: BTreeMap::new(),
        };
        library.deduplicate()?;
        Ok(library)
    }

    fn deduplicate(&mut self) -> Result<()> {
        let mut by_id: BTreeMap<&str, Vec<&Origin>> = BTreeMap::new();
        for (origin, record) in &self.records {
            for id in &record.identifiers {
                by_id.entry(id).or_default().push(origin);
            }
        }
        let mut remaining: BTreeSet<_> = self.records.keys().collect();
        while let Some(seed) = remaining.pop_first() {
            let mut pending = vec![seed];
            let mut identifiers = BTreeSet::new();
            let mut origins = BTreeSet::new();
            while let Some(origin) = pending.pop() {
                origins.insert(origin.clone());
                for alias in &self.records[origin].identifiers {
                    if identifiers.insert(alias.clone()) {
                        for &other in &by_id[alias.as_str()] {
                            if remaining.remove(other) {
                                pending.push(other);
                            }
                        }
                    }
                }
            }
            let id = canonical_id(&identifiers)?;
            let mut sources = origins.iter().map(|key| &self.records[key]);
            let first = sources.next().expect("each component includes its seed");
            let source_iter = || origins.iter().map(|key| &self.records[key]);
            let year = source_iter().find_map(|r| r.metadata.year);
            let authors = source_iter()
                .find(|r| !r.metadata.authors.is_empty())
                .map(|r| r.metadata.authors.clone())
                .unwrap_or_default();
            let access = if source_iter().any(|r| r.access == Access::Open) {
                Access::Open
            } else if source_iter().any(|r| r.access == Access::Restricted) {
                Access::Restricted
            } else {
                Access::MetadataOnly
            };
            for alias in &identifiers {
                self.aliases.insert(alias.clone(), id.clone());
            }
            self.papers.insert(
                id.clone(),
                UnifiedPaper {
                    id,
                    identifiers,
                    title: first.metadata.title.clone(),
                    year,
                    authors,
                    origins,
                    access,
                },
            );
        }
        Ok(())
    }

    pub fn papers(&self) -> &BTreeMap<String, UnifiedPaper> {
        &self.papers
    }
    pub fn paper(&self, alias: &str) -> Option<&UnifiedPaper> {
        self.papers.get(self.aliases.get(alias)?)
    }
    pub fn source(&self, origin: &Origin) -> Option<&SourceRecord> {
        self.records.get(origin)
    }

    /// Compare two pinned observations of a work. Missing identifiers or fields stay unknown.
    pub fn verify_metadata(
        &self,
        observed: &Origin,
        authority: &Origin,
    ) -> Result<MetadataVerification> {
        let a = self
            .source(observed)
            .ok_or_else(|| invalid("Unknown observed record."))?;
        let b = self
            .source(authority)
            .ok_or_else(|| invalid("Unknown authority record."))?;
        let agrees = |prefix: &str| {
            let lookup = |r: &SourceRecord| {
                r.identifiers
                    .iter()
                    .find(|s| s.starts_with(prefix))
                    .cloned()
            };
            lookup(a).zip(lookup(b)).map(|(x, y)| x == y)
        };
        Ok(MetadataVerification {
            observed: observed.clone(),
            authority: authority.clone(),
            doi: agrees("doi:"),
            pmid: agrees("pmid:"),
            fields: field_agreement(&a.metadata, &b.metadata),
        })
    }
}

#[derive(Debug, Serialize)]
pub struct MetadataVerification {
    pub observed: Origin,
    pub authority: Origin,
    pub doi: Option<bool>,
    pub pmid: Option<bool>,
    pub fields: FieldAgreement,
}

fn canonical_id(keys: &BTreeSet<String>) -> Result<String> {
    let mut canonical = None;
    for prefix in ["doi:", "pmid:", "pmcid:", "arxiv:"] {
        let mut matching = keys
            .range(prefix.to_owned()..)
            .take_while(|id| id.starts_with(prefix));
        if let Some(first) = matching.next() {
            if matching.next().is_some() {
                return Err(invalid("Linked records contain conflicting identifiers."));
            }
            canonical.get_or_insert(first);
        }
    }
    canonical
        .or_else(|| keys.first())
        .cloned()
        .ok_or_else(|| invalid("A paper has no identity."))
}
