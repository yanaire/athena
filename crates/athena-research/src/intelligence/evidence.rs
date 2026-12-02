//! Claim assessments over exact spans of text attributed to a discovery record.
use super::{invalid, Access, Library, Origin, Result, UnifiedPaper};
use athena_storage::{publication::Receipt, DesktopStore};
use serde::Serialize;
use std::{collections::BTreeMap, ops::Range};

/// The operator attributes an existing project text edition to a specific record.
/// Neither kind represents a download performed or authenticated by this module.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TextSource {
    OperatorSuppliedOpenFullText,
    OperatorSuppliedExcerpt,
}

#[derive(Debug)]
pub struct Document {
    origin: Origin,
    edition: Receipt,
    source: TextSource,
    text: String,
}

impl Document {
    /// Reopen a pinned text edition. Only the selected record can establish OA
    /// for a full-text attribution. An excerpt confers access only to its bytes.
    pub fn load(
        store: &DesktopStore,
        library: &Library,
        origin: &Origin,
        pin: &Receipt,
        source: TextSource,
    ) -> Result<Self> {
        let record = library
            .source(origin)
            .ok_or_else(|| invalid("Unknown text origin."))?;
        if source == TextSource::OperatorSuppliedOpenFullText && record.access != Access::Open {
            return Err(invalid("Full text requires an open-access origin."));
        }
        let (edition, bytes) = store.publication(&library.project, &pin.name, pin.version)?;
        if edition != *pin || !matches!(edition.media_type.as_str(), "text/plain" | "text/markdown")
        {
            return Err(invalid("Select an exact project text edition."));
        }
        let text = String::from_utf8(bytes).map_err(|_| invalid("Evidence text must be UTF-8."))?;
        if text.trim().is_empty() {
            return Err(invalid("Evidence text is empty."));
        }
        Ok(Self {
            origin: origin.clone(),
            edition,
            source,
            text,
        })
    }

    pub fn text(&self) -> &str {
        &self.text
    }
}

/// The reviewer's judgment about the selected passage in relation to one claim.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Finding {
    Supports,
    Contradicts,
    Insufficient,
}

pub struct SpanSelection<'a> {
    pub document: &'a Document,
    /// Half-open UTF-8 byte offsets into this exact text edition.
    pub bytes: Range<usize>,
    pub finding: Finding,
}

#[derive(Debug, Serialize)]
pub struct EvidenceSpan {
    pub origin: Origin,
    pub edition: Receipt,
    pub source: TextSource,
    pub bytes: Range<usize>,
    pub quote: String,
    pub finding: Finding,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClaimStatus {
    Supported,
    Contradicted,
    Unsupported,
    #[serde(rename = "unverified_no_fulltext")]
    UnverifiedNoFulltext,
}

#[derive(Debug, Serialize)]
pub struct Claim {
    pub statement: String,
    pub status: ClaimStatus,
    pub spans: Vec<EvidenceSpan>,
}

/// The library supplies work identities and source locators. Only reviewed spans
/// supplied for the individual claim can influence its substantive assessment.
pub struct EvidenceGraph<'a> {
    library: &'a Library,
    claims: BTreeMap<String, BTreeMap<String, Claim>>,
}

#[derive(Debug, Serialize)]
pub struct ReviewRow<'a> {
    pub paper: &'a UnifiedPaper,
    pub claims: Vec<&'a Claim>,
}

#[derive(Debug, Serialize)]
pub struct Review<'a> {
    pub project: &'a str,
    pub question: &'a str,
    pub rows: Vec<ReviewRow<'a>>,
}

impl<'a> EvidenceGraph<'a> {
    pub fn new(library: &'a Library) -> Self {
        Self {
            library,
            claims: BTreeMap::new(),
        }
    }

    /// Replace an assessment after validating every selection. With mixed findings,
    /// counterevidence takes precedence and the review retains both sides. Insufficient
    /// passages yield Unsupported. No passages means no text examined for this claim.
    pub fn assess(
        &mut self,
        paper: &str,
        statement: &str,
        selections: &[SpanSelection<'_>],
    ) -> Result<ClaimStatus> {
        let work = self
            .library
            .paper(paper)
            .ok_or_else(|| invalid("Unknown claim paper."))?;
        let statement = statement.trim();
        if statement.is_empty() {
            return Err(invalid("Enter a claim to assess."));
        }
        let mut spans = BTreeMap::new();
        for selection in selections {
            let doc = selection.document;
            if doc.edition.project != self.library.project || !work.origins.contains(&doc.origin) {
                return Err(invalid(
                    "Selected text belongs to a different project or paper.",
                ));
            }
            let bytes = &selection.bytes;
            let quote = doc
                .text
                .get(bytes.clone())
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| invalid("Select a nonempty UTF-8 byte range in the pinned text."))?;
            let key = (
                &doc.origin,
                &doc.edition.name,
                doc.edition.version,
                doc.source,
                bytes.start,
                bytes.end,
            );
            let span = EvidenceSpan {
                origin: doc.origin.clone(),
                edition: doc.edition.clone(),
                source: doc.source,
                bytes: bytes.clone(),
                quote: quote.to_owned(),
                finding: selection.finding,
            };
            if let Some(previous) = spans.insert(key, span) {
                if previous.finding != selection.finding {
                    return Err(invalid(
                        "One passage has conflicting findings for the same claim.",
                    ));
                }
            }
        }
        let spans: Vec<_> = spans.into_values().collect();
        let status = if spans.is_empty() {
            ClaimStatus::UnverifiedNoFulltext
        } else if spans.iter().any(|s| s.finding == Finding::Contradicts) {
            ClaimStatus::Contradicted
        } else if spans.iter().any(|s| s.finding == Finding::Supports) {
            ClaimStatus::Supported
        } else {
            ClaimStatus::Unsupported
        };
        self.claims.entry(work.id.clone()).or_default().insert(
            statement.to_owned(),
            Claim {
                statement: statement.to_owned(),
                status,
                spans,
            },
        );
        Ok(status)
    }

    /// Emit all works, including metadata-only context, in canonical identifier order.
    pub fn review<'g>(&'g self, question: &'g str) -> Review<'g> {
        let rows = self
            .library
            .papers()
            .values()
            .map(|paper| ReviewRow {
                paper,
                claims: self
                    .claims
                    .get(&paper.id)
                    .into_iter()
                    .flat_map(|claims| claims.values())
                    .collect(),
            })
            .collect();
        Review {
            project: &self.library.project,
            question,
            rows,
        }
    }
}
