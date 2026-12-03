//! Offline acceptance case. All records, identifiers and measurements are synthetic.
#![forbid(unsafe_code)]
use athena_research::{
    discovery::Search,
    intelligence::{
        Access, CitationGraph, ClaimStatus, Direction, Document, EvidenceGraph, Finding, Library,
        Origin, Provider, RelatedPaper, SpanSelection, TextSource,
    },
};
use athena_storage::{publication::Receipt, DesktopStore};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tempfile::TempDir;

const PROJECT: &str = "emg-study";
const QUERY: &str = "surface EMG hand gesture classification";
const QUESTION: &str = "How does participant-held-out evaluation affect gesture classification?";
const TITLE: &str = "Surface EMG classification of six hand gestures";
const SEED: &str = "doi:10.5555/emg";
const PEER: &str = "doi:10.5555/emg-peer";
const SURVEY: &str = "doi:10.5555/emg-survey";
const WEAK: &str = "doi:10.5555/emg-transfer";
const SHARED: &str = "doi:10.5555/shared";
const ARXIV: &str = "arxiv:2405.01234";
const PMID: &str = "pmid:123";
const PMCID: &str = "pmcid:PMC456";

struct Study {
    store: DesktopStore,
    pins: Vec<Receipt>,
    _dir: TempDir,
}

impl Study {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = DesktopStore::open(&dir.path().join("private/study.db"), None).unwrap();
        store.create_project(PROJECT, "EMG review").unwrap();
        let mut study = Self {
            store,
            pins: Vec::new(),
            _dir: dir,
        };
        study.batch(Provider::Crossref, QUERY, &[
            json!({"DOI":"doi: 10.5555/EMG","title":[TITLE],"issued":{"date-parts":[[2024]]},
                "author":[{"given":"Ada","family":"Lee"}],"reference":[{"DOI":"10.5555/shared"}]}),
            json!({"DOI":"10.5555/emg-peer","title":["A second EMG classifier"],"reference":[{"DOI":"10.5555/SHARED"}]}),
            json!({"DOI":"10.5555/emg-survey","title":["EMG classifier survey"],
                "reference":[{"DOI":"10.5555/emg"},{"DOI":"10.5555/emg-peer"},{"DOI":"10.5555/emg-transfer"}]}),
            json!({"DOI":"10.5555/emg-transfer","title":["Transfer across recording sessions"]}),
        ]);
        study.batch(Provider::OpenAlex, QUERY, &[json!({
            "id":"https://openalex.org/W1","doi":"https://dx.doi.org/10.5555/EmG",
            "display_name":TITLE,"publication_year":2024,"ids":{"pmid":"https://pubmed.ncbi.nlm.nih.gov/00123/"},
            "authorships":[{"author":{"display_name":"Ada Lee"}}],
            "open_access":{"is_oa":false,"oa_url":"https://example.invalid/landing"}
        })]);
        study.batch(Provider::Pubmed, QUERY, &[json!({
            "uid":"00123","title":TITLE,"articleids":[{"idtype":"pmc","value":"pmcid: PMC00456"}]
        })]);
        study.batch(
            Provider::SemanticScholar,
            QUERY,
            &[json!({
                "paperId":"s1","title":TITLE,"externalIds":{"PubMed":"123","ArXiv":"2405.01234v1"},
                "citations":[{"externalIds":{"DOI":"10.5555/emg-survey"}}],
                "references":[{"externalIds":{"DOI":"10.5555/shared"}}]
            })],
        );
        study.batch(
            Provider::EuropePmc,
            QUERY,
            &[json!({
                "source":"PMC","id":"PMC456","pmcid":"PMC456","title":TITLE,"isOpenAccess":"Y"
            })],
        );
        study.batch(
            Provider::Unpaywall,
            "10.5555/emg",
            &[json!({
                "doi":"10.5555/emg","title":TITLE,"is_oa":true
            })],
        );
        study.batch(
            Provider::Unpaywall,
            "10.5555/emg-peer",
            &[json!({
                "doi":"10.5555/emg-peer","title":"A second EMG classifier","is_oa":false,
                "best_oa_location":{"url":"https://example.invalid/paper.pdf"}
            })],
        );
        study.batch(
            Provider::Arxiv,
            QUERY,
            &[json!({
                "id":"https://arxiv.org/abs/2405.01234v2","title":TITLE,"published":"2024-05-01",
                "summary":"Metadata includes a claim about perfect accuracy."
            })],
        );
        study
    }

    fn batch(&mut self, provider: Provider, query: &str, raw: &[Value]) {
        let name = provider.adapter().name;
        let batch = Search {
            provider: name.into(),
            query: query.into(),
            retrieved_unix: 100,
            papers: raw
                .iter()
                .map(|r| provider.parse_record(r).unwrap())
                .collect(),
        };
        self.pins.push(
            self.store
                .publish(
                    PROJECT,
                    &format!("discovery-{name}.json"),
                    "application/json",
                    None,
                    &serde_json::to_vec(&batch).unwrap(),
                )
                .unwrap(),
        );
    }

    fn library(&self) -> Library {
        Library::load(&self.store, PROJECT, &self.pins).unwrap()
    }

    fn text(&self, name: &str, text: &str) -> Receipt {
        self.store
            .publish(PROJECT, name, "text/plain", None, text.as_bytes())
            .unwrap()
    }
}

fn origin<'a>(library: &'a Library, paper: &str, provider: Provider) -> &'a Origin {
    library
        .paper(paper)
        .unwrap()
        .origins
        .iter()
        .find(|o| o.provider == provider)
        .unwrap()
}

#[test]
fn transitive_identifiers_preserve_all_seven_pinned_observations() {
    let study = Study::new();
    let library = study.library();
    let work = library.paper(SEED).unwrap();
    assert_eq!(library.papers().len(), 4);
    for alias in [PMID, PMCID, ARXIV, "openalex:W1", "semantic-scholar:s1"] {
        assert_eq!(library.paper(alias).unwrap().id, SEED);
    }
    assert_eq!(work.origins.len(), Provider::ALL.len());
    for provider in Provider::ALL {
        let locator = origin(&library, SEED, provider);
        let source = library.source(locator).unwrap();
        let (edition, bytes) = study
            .store
            .publication(PROJECT, &source.edition.name, locator.version)
            .unwrap();
        let saved: Search = serde_json::from_slice(&bytes).unwrap();
        let raw = &saved.papers[locator.index].raw;
        assert_eq!(edition.sha256, locator.edition_sha256);
        assert_eq!(source.edition, edition);
        assert_eq!(&source.metadata.raw, raw);
        assert_eq!(
            source.record_sha256,
            format!("{:x}", Sha256::digest(serde_json::to_vec(raw).unwrap()))
        );
        assert_eq!(source.retrieved_unix, 100);
        assert_eq!(
            source.query,
            if provider == Provider::Unpaywall {
                "10.5555/emg"
            } else {
                QUERY
            }
        );
    }
    let arxiv = library
        .source(origin(&library, SEED, Provider::Arxiv))
        .unwrap();
    assert_eq!(
        arxiv.metadata.raw["id"],
        "https://arxiv.org/abs/2405.01234v2"
    );

    let crossref = origin(&library, SEED, Provider::Crossref);
    let check = library
        .verify_metadata(origin(&library, SEED, Provider::OpenAlex), crossref)
        .unwrap();
    assert_eq!(check.doi, Some(true));
    assert_eq!(check.pmid, None);
    assert!(check.fields.title);
    assert_eq!(check.fields.year, Some(true));
    assert_eq!(check.fields.ordered_author_names, Some(true));
    let mut graph = EvidenceGraph::new(&library);
    assert_eq!(
        graph
            .assess(PMID, "The classifier achieved perfect accuracy.", &[])
            .unwrap(),
        ClaimStatus::UnverifiedNoFulltext
    );
}

#[test]
fn citation_traversal_and_related_ranking_count_distinct_works() {
    let graph = CitationGraph::from_library(&Study::new().library());
    let edge = graph
        .edges()
        .find(|e| e.citing == SURVEY && e.cited == SEED)
        .unwrap();
    assert_eq!(
        edge.origins.iter().map(|o| o.provider).collect::<Vec<_>>(),
        [Provider::Crossref, Provider::SemanticScholar]
    );
    assert_eq!(
        graph.traverse(SEED, Direction::Citing, 2, 10),
        [(SEED.into(), 0), (SURVEY.into(), 1)]
    );
    assert_eq!(
        graph.traverse(SURVEY, Direction::Cited, 2, 10),
        [
            (SURVEY.into(), 0),
            (SEED.into(), 1),
            (PEER.into(), 1),
            (WEAK.into(), 1),
            (SHARED.into(), 2)
        ]
    );
    assert_eq!(
        graph.traverse(SURVEY, Direction::Cited, 1, 2),
        [(SURVEY.into(), 0), (SEED.into(), 1)]
    );
    assert_eq!(
        graph.related(SEED, 3),
        [
            RelatedPaper {
                paper: PEER.into(),
                co_citations: 1,
                shared_references: 1
            },
            RelatedPaper {
                paper: WEAK.into(),
                co_citations: 1,
                shared_references: 0
            },
        ]
    );
    assert_eq!(graph.related(SEED, 1).len(), 1);
}

#[test]
fn text_access_is_origin_scoped_and_editions_are_checked() {
    let study = Study::new();
    let library = study.library();
    let text = study.text("reviewed.txt", "Surface EMG recordings were acquired.");
    assert_eq!(library.paper(SEED).unwrap().access, Access::Open);
    assert_eq!(library.paper(PEER).unwrap().access, Access::Restricted);
    assert_eq!(library.paper(WEAK).unwrap().access, Access::MetadataOnly);
    for (paper, provider) in [
        (SEED, Provider::OpenAlex),
        (SEED, Provider::Pubmed),
        (PEER, Provider::Unpaywall),
        (WEAK, Provider::Crossref),
    ] {
        assert!(Document::load(
            &study.store,
            &library,
            origin(&library, paper, provider),
            &text,
            TextSource::OperatorSuppliedOpenFullText
        )
        .is_err());
    }
    let open = origin(&library, SEED, Provider::Arxiv);
    let source = TextSource::OperatorSuppliedOpenFullText;
    let load = |pin| Document::load(&study.store, &library, open, pin, source);
    assert!(load(&library.source(open).unwrap().edition).is_err());
    let mut forged = text.clone();
    forged.sha256 = "0".repeat(64);
    assert!(load(&forged).is_err());
    study
        .store
        .create_project("other", "Other project")
        .unwrap();
    let foreign = study
        .store
        .publish("other", &text.name, "text/plain", None, b"Other text")
        .unwrap();
    assert!(load(&foreign).is_err());
    let doc = load(&text).unwrap();
    let mut evidence = EvidenceGraph::new(&library);
    let wrong_work = SpanSelection {
        document: &doc,
        bytes: 0..doc.text().len(),
        finding: Finding::Supports,
    };
    assert!(evidence
        .assess(PEER, "Recordings were acquired.", &[wrong_work])
        .is_err());
}

fn passage<'a>(document: &'a Document, quote: &str, finding: Finding) -> SpanSelection<'a> {
    let start = document.text().find(quote).unwrap();
    SpanSelection {
        document,
        bytes: start..start + quote.len(),
        finding,
    }
}

#[test]
fn review_is_reproducible_and_every_assessment_retains_its_examined_text() {
    let study = Study::new();
    let measured = "Held-out accuracy was 71%.";
    let protocol = "Six gestures were recorded.";
    let full = study.text(
        "arxiv-v2.txt",
        &format!("µV signals. {protocol} {measured}"),
    );
    let excerpt = study.text("peer-excerpt.txt", "The electrodes were bipolar.");
    // A newer publication must not move earlier evidence offsets.
    study.text("arxiv-v2.txt", "Revised transcription.");
    let build = |library: &Library, reverse: bool| {
        let mut graph = EvidenceGraph::new(library);
        let arxiv = origin(library, SEED, Provider::Arxiv);
        let doc = Document::load(
            &study.store,
            library,
            arxiv,
            &full,
            TextSource::OperatorSuppliedOpenFullText,
        )
        .unwrap();
        let peer = Document::load(
            &study.store,
            library,
            origin(library, PEER, Provider::Unpaywall),
            &excerpt,
            TextSource::OperatorSuppliedExcerpt,
        )
        .unwrap();
        let mut cases = vec![
            (
                PMID,
                "Six gestures were recorded.",
                vec![passage(&doc, protocol, Finding::Supports)],
                ClaimStatus::Supported,
            ),
            (
                ARXIV,
                "Held-out accuracy was perfect.",
                vec![
                    passage(&doc, measured, Finding::Contradicts),
                    passage(&doc, protocol, Finding::Insufficient),
                ],
                ClaimStatus::Contradicted,
            ),
            (
                PEER,
                "Participants were held out.",
                vec![passage(&peer, peer.text(), Finding::Insufficient)],
                ClaimStatus::Unsupported,
            ),
            (
                WEAK,
                "The classifier generalized across sessions.",
                vec![],
                ClaimStatus::UnverifiedNoFulltext,
            ),
        ];
        if reverse {
            cases.reverse();
        }
        for (paper, statement, mut spans, expected) in cases {
            if reverse {
                spans.reverse();
            }
            assert_eq!(graph.assess(paper, statement, &spans).unwrap(), expected);
        }
        for range in [1..2, 2..2, 0..usize::MAX] {
            assert!(graph
                .assess(
                    SEED,
                    protocol,
                    &[SpanSelection {
                        document: &doc,
                        bytes: range,
                        finding: Finding::Supports
                    }]
                )
                .is_err());
        }
        serde_json::to_string(&graph.review(QUESTION)).unwrap()
    };
    let output = build(&study.library(), false);
    // Vary edition order independently of both claim and span order.
    let reversed: Vec<_> = study.pins.iter().rev().cloned().collect();
    let library = Library::load(&study.store, PROJECT, &reversed).unwrap();
    assert_eq!(output, build(&library, true));
    let review: Value = serde_json::from_str(&output).unwrap();
    assert_eq!(review["project"], PROJECT);
    assert_eq!(review["question"], QUESTION);
    let rows = review["rows"].as_array().unwrap();
    let ids: Vec<_> = rows
        .iter()
        .map(|row| row["paper"]["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, [SEED, PEER, SURVEY, WEAK]);
    let claims = rows[0]["claims"].as_array().unwrap();
    assert_eq!(claims.len(), 2);
    assert_eq!(claims[0]["status"], "contradicted");
    assert_eq!(claims[1]["status"], "supported");
    let measured_span = &claims[0]["spans"][1];
    assert_eq!(measured_span["quote"], measured);
    assert_eq!(measured_span["finding"], "contradicts");
    assert_eq!(measured_span["source"], "operator_supplied_open_full_text");
    assert_eq!(
        measured_span["origin"],
        json!(origin(&library, SEED, Provider::Arxiv))
    );
    assert_eq!(measured_span["edition"], json!(full));
    let (_, bytes) = study
        .store
        .publication(PROJECT, &full.name, full.version)
        .unwrap();
    let range = &measured_span["bytes"];
    assert_eq!(
        &bytes[range["start"].as_u64().unwrap() as usize..range["end"].as_u64().unwrap() as usize],
        measured.as_bytes()
    );
    assert_eq!(claims[1]["spans"][0]["quote"], protocol);
    let peer_claim = &rows[1]["claims"][0];
    assert_eq!(peer_claim["status"], "unsupported");
    assert_eq!(
        peer_claim["spans"][0]["source"],
        "operator_supplied_excerpt"
    );
    assert_eq!(peer_claim["spans"][0]["edition"], json!(excerpt));
    assert_eq!(rows[2]["claims"], json!([]));
    assert_eq!(rows[3]["claims"][0]["status"], "unverified_no_fulltext");
    assert_eq!(rows[3]["claims"][0]["spans"], json!([]));
}
