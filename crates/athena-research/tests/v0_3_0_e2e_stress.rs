#![forbid(unsafe_code)]

use async_trait::async_trait;
use athena_core::{
    network::NetworkPolicy, EngineError, ModelDelta, ModelRequest, Provider, TurnEnd,
};
use athena_research::{
    autonomous::{
        AutonomousMissionSpec, DurableMission, Endpoint, JournalEvent, MissionScope,
        ProviderRouter, Range, RcBounds, RcParameters, ResearchRole, RunStatus, SteeringDirective,
        StopReason,
    },
    discovery::Search,
    intelligence::{
        live::{self, Credentials, LiveClient, Page, PageQuery, PaperRef, PdfPage, SearchStatus},
        Provider as LiteratureProvider,
    },
    literature_pdf,
};
use athena_runtime::CancellationToken;
use athena_storage::DesktopStore;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fmt::Write,
    future::Future,
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::{Barrier, Notify};

fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[derive(Clone, Copy)]
struct Lab {
    project: &'static str,
    session: &'static str,
    resistance: f64,
    transient: Option<&'static str>,
    cancel: bool,
}

const LABS: [Lab; 3] = [
    Lab {
        project: "red",
        session: "red-rc",
        resistance: 1024.,
        transient: Some("provider_timeout"),
        cancel: false,
    },
    Lab {
        project: "green",
        session: "green-rc",
        resistance: 4096.,
        transient: Some("provider_rate_limit"),
        cancel: false,
    },
    Lab {
        project: "blue",
        session: "blue-rc",
        resistance: 16384.,
        transient: None,
        cancel: true,
    },
];
const CAPACITANCE: f64 = 1e-7;

impl Lab {
    fn bounds(self, narrowed: bool) -> RcBounds {
        let (min, max) = if narrowed { (1., 1.5) } else { (0.75, 2.) };
        RcBounds {
            resistance_ohm: Range {
                min: min * self.resistance,
                max: max * self.resistance,
            },
            capacitance_f: Range {
                min: CAPACITANCE,
                max: CAPACITANCE,
            },
        }
    }

    fn spec(self) -> AutonomousMissionSpec {
        let target = (std::f64::consts::TAU * (self.resistance * CAPACITANCE)).recip();
        let mut spec = AutonomousMissionSpec::rc_low_pass(target, 0., self.bounds(false));
        spec.objective = self.project.into();
        spec.max_iterations = 2;
        let endpoint = |model: &str| Endpoint {
            provider: "fixture".into(),
            model: model.into(),
        };
        for role in [
            ResearchRole::Chief,
            ResearchRole::Worker,
            ResearchRole::Moonshot,
        ] {
            let binding = spec.roles.get_mut(&role).unwrap();
            binding.primary = endpoint(if role == ResearchRole::Chief {
                "chief"
            } else {
                "propose"
            });
            if role == ResearchRole::Chief {
                binding.fallback = Some(endpoint("fallback"));
            }
        }
        spec
    }
}

struct Mock<'a> {
    lab: Lab,
    chiefs: &'a Barrier,
    worker_entered: Notify,
}

impl<'a> Mock<'a> {
    fn new(lab: Lab, chiefs: &'a Barrier) -> Self {
        Self {
            lab,
            chiefs,
            worker_entered: Notify::new(),
        }
    }

    fn router(&self) -> ProviderRouter<'_> {
        let mut router = ProviderRouter::default();
        router.register(self).unwrap();
        router
    }
}

#[async_trait]
impl Provider for Mock<'_> {
    fn id(&self) -> &str {
        "fixture"
    }

    async fn stream(
        &self,
        request: &ModelRequest,
        emit: &mut (dyn FnMut(ModelDelta) -> Result<(), EngineError> + Send),
    ) -> Result<TurnEnd, EngineError> {
        assert!(request.tools.is_empty());
        let wire: Value = serde_json::from_str(&request.messages[1].content).unwrap();
        let chief = request.model != "propose";
        let assignment = &wire[if chief { "Chief" } else { "Propose" }];
        let round = assignment["iteration"].as_u64().unwrap();
        assert!(matches!(round, 1 | 2));
        assert_eq!(assignment["objective"], self.lab.project);
        assert_eq!(assignment["bounds"], json!(self.lab.bounds(round == 2)));
        if round == 1 {
            assert!(assignment["incumbent"].is_null());
        } else {
            assert_eq!(
                assignment["incumbent"][0]["resistance_ohm"],
                self.lab.resistance * 1.5
            );
        }
        let hypothesis = format!("Measure {} round {round}", self.lab.project);
        let reply = if chief {
            if request.model == "chief" {
                // All three real advances have durably entered this round before any gets a reply.
                tokio::time::timeout(Duration::from_secs(5), self.chiefs.wait())
                    .await
                    .expect("three concurrent chiefs");
                if let (1, Some(code)) = (round, self.lab.transient) {
                    return Err(EngineError::new(code, "Injected first-round failure"));
                }
            } else {
                assert_eq!(request.model, "fallback");
                assert!(round == 1 && self.lab.transient.is_some());
            }
            json!({"Hypothesis": hypothesis})
        } else {
            assert_eq!(assignment["hypothesis"], hypothesis);
            let role = assignment["role"].as_str().unwrap();
            if self.lab.cancel && round == 2 && role == "Worker" {
                self.worker_entered.notify_one();
                return std::future::pending().await;
            }
            let factors: &[f64] = match (round, role) {
                (1, "Worker") => &[1.5, 1.75],
                (1, "Moonshot") => &[2.],
                (2, "Worker") => &[1., 1.25],
                (2, "Moonshot") => &[1.375],
                _ => panic!("unexpected proposal {round}/{role}"),
            };
            let parts: Vec<_> = factors
                .iter()
                .map(|f| RcParameters {
                    resistance_ohm: self.lab.resistance * f,
                    capacitance_f: CAPACITANCE,
                })
                .collect();
            json!({"Proposals": {"candidates": parts, "self_assessment": "Await the sweep."}})
        };
        emit(ModelDelta::Text(reply.to_string()))?;
        Ok(TurnEnd {
            tool_calls: vec![],
            usage: Default::default(),
        })
    }
}

// Separate runtime threads share the same DesktopStore. Only the mock provider is substituted.
fn in_parallel<T: Send, F: Future<Output = T>>(work: impl Fn(usize) -> F + Sync) -> Vec<T> {
    thread::scope(|scope| {
        let work = &work;
        let tasks: Vec<_> = (0..LABS.len())
            .map(|i| {
                scope.spawn(move || {
                    tokio::runtime::Builder::new_current_thread()
                        .enable_time()
                        .build()
                        .unwrap()
                        .block_on(work(i))
                })
            })
            .collect();
        tasks.into_iter().map(|t| t.join().unwrap()).collect()
    })
}

#[test]
fn parallel_missions_recover_cancel_and_reproduce_their_scoped_sweeps() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("lab/missions.db");
    let store = DesktopStore::open(&path, None).unwrap();
    for lab in LABS {
        store.create_project(lab.project, lab.project).unwrap();
        store
            .create_session(lab.project, lab.session, "RC design")
            .unwrap();
    }
    let chiefs = Barrier::new(LABS.len());
    let paused = in_parallel(|i| {
        let (store, chiefs) = (&store, &chiefs);
        async move {
            let lab = LABS[i];
            let mock = Mock::new(lab, chiefs);
            let mut mission =
                DurableMission::create(store, lab.project, lab.session, lab.spec()).unwrap();
            mission.start(store, &CancellationToken::new()).unwrap();
            assert_eq!(
                mission.advance(store, &mock.router()).await.unwrap(),
                RunStatus::Running
            );
            let best = mission.engine().unwrap().best().unwrap().unwrap();
            assert_eq!(best.parameters.resistance_ohm, lab.resistance * 1.5);
            mission
                .steer(
                    store,
                    SteeringDirective::Pause {
                        note: "Check component stock".into(),
                    },
                )
                .unwrap();
            (
                mission.scope().clone(),
                mission.engine().unwrap().blackboard().head().to_owned(),
                best,
            )
        }
    });
    drop(store);

    let store = DesktopStore::open_existing(&path).unwrap();
    let results = in_parallel(|i| {
        let (store, chiefs, paused) = (&store, &chiefs, &paused[i]);
        async move {
            let lab = LABS[i];
            let (scope, head, best) = paused;
            let token = CancellationToken::new();
            let mock = Mock::new(lab, chiefs);
            let routes = mock.router();
            let mut mission = DurableMission::load(store, scope.clone(), &token).unwrap();
            assert_eq!(
                mission.advance(store, &routes).await.unwrap(),
                RunStatus::Paused
            );
            let engine = mission.engine().unwrap();
            assert_eq!(engine.blackboard().head(), head);
            assert_eq!(engine.best().unwrap().as_ref(), Some(best));
            assert_eq!(engine.active_bounds(), lab.bounds(false));
            mission
                .steer(
                    store,
                    SteeringDirective::NarrowBounds {
                        bounds: lab.bounds(true),
                        note: "In-stock range".into(),
                    },
                )
                .unwrap();
            assert_eq!(mission.engine().unwrap().status(), RunStatus::Paused);
            mission
                .steer(
                    store,
                    SteeringDirective::Resume {
                        note: "Measure stocked parts".into(),
                    },
                )
                .unwrap();

            let observe = async {
                if lab.cancel {
                    tokio::time::timeout(Duration::from_secs(5), mock.worker_entered.notified())
                        .await
                        .expect("worker entered the provider");
                    let saved =
                        DurableMission::load(store, scope.clone(), &CancellationToken::new())
                            .unwrap();
                    assert!(saved.in_flight());
                    assert_eq!(
                        saved.engine().unwrap().status(),
                        RunStatus::Stopped(StopReason::Interrupted)
                    );
                    token.cancel();
                }
            };
            let (outcome, ()) = tokio::join!(mission.advance(store, &routes), observe);
            let reason = if lab.cancel {
                StopReason::Cancelled
            } else {
                StopReason::ToleranceMet
            };
            assert_eq!(outcome.unwrap(), RunStatus::Stopped(reason));
            mission.engine().unwrap().result().unwrap().unwrap().sha256
        }
    });
    drop(store);

    let store = DesktopStore::open_existing(&path).unwrap();
    for (i, lab) in LABS.into_iter().enumerate() {
        let scope = &paused[i].0;
        let mission =
            DurableMission::load(&store, scope.clone(), &CancellationToken::new()).unwrap();
        assert!(!mission.in_flight());
        let engine = mission.engine().unwrap();
        let result = engine.result().unwrap().unwrap();
        assert_eq!(result.sha256, results[i]);
        let (rounds, units, reason) = if lab.cancel {
            (1, 8, StopReason::Cancelled)
        } else {
            (2, 13, StopReason::ToleranceMet)
        };
        assert_eq!(
            (
                result.iterations_completed,
                result.units_spent,
                result.reason
            ),
            (rounds, units, reason)
        );
        let winner = result.winner.unwrap();
        assert_eq!(
            winner.parameters.resistance_ohm,
            lab.resistance * if lab.cancel { 1.5 } else { 1. }
        );
        assert_eq!(engine.active_bounds(), lab.bounds(true));
        let entries = engine.blackboard().entries();
        assert!(
            matches!(entries[winner.verdict].event, JournalEvent::VerifierVerdict {evaluation, accepted: true, ..} if evaluation == winner.evaluation)
        );
        assert!(
            matches!(entries[winner.evaluation].event, JournalEvent::DeterministicEvaluation {candidate, measurement} if candidate == winner.candidate && measurement == winner.measurement)
        );
        check_mission_receipts(&store, lab, &mission, rounds as usize * 3);

        for other in LABS.iter().filter(|o| o.project != lab.project) {
            let foreign = MissionScope::new(other.project, other.session, &scope.id()).unwrap();
            assert!(
                matches!(DurableMission::load(&store, foreign, &CancellationToken::new()), Err(e) if e.code == "mission_not_found")
            );
        }
    }
}

// Reconstruct the published bytes directly from the candidate and the documented 17-point sweep.
fn sweep_receipt(parameters: RcParameters, candidate: &str) -> Vec<u8> {
    let tau = std::f64::consts::TAU * (parameters.resistance_ohm * parameters.capacitance_f);
    let cutoff = 1. / tau;
    let mut csv = String::from("frequency_hz,power_gain\n");
    for octave in -8..=8 {
        let hz = cutoff * 2f64.powi(octave);
        let gain = (1. + (hz * tau).powi(2)).recip();
        writeln!(csv, "{hz:.17e},{gain:.17e}").unwrap();
    }
    serde_json::to_vec(&json!({
        "method": "Ideal RC half-power frequency sweep", "parameters": parameters, "candidate_sha256": candidate,
        "cutoff_hz": cutoff, "trace_csv": csv,
        "execution": {"tool_id":"ideal-rc-response", "evaluator":"native", "trace_sha256":sha(csv.as_bytes())}
    })).unwrap()
}

fn check_mission_receipts(
    store: &DesktopStore,
    lab: Lab,
    mission: &DurableMission,
    expected: usize,
) {
    let entries = mission.engine().unwrap().blackboard().entries();
    let mut failures = Vec::new();
    let mut sweeps = 0;
    for (i, entry) in entries.iter().enumerate() {
        if let JournalEvent::ExecutionFailed {
            execution,
            error_code,
        } = &entry.event
        {
            failures.push(error_code.as_str());
            if Some(error_code.as_str()) == lab.transient {
                let JournalEvent::ExecutionStarted {
                    role: ResearchRole::Chief,
                    endpoint,
                    assignment_sha256,
                } = &entries[*execution].event
                else {
                    panic!("expected failed chief")
                };
                assert_eq!(endpoint.model, "chief");
                assert!(
                    matches!(&entries[i+1].event, JournalEvent::ExecutionStarted { role: ResearchRole::Chief, endpoint, assignment_sha256: retry } if endpoint.model == "fallback" && retry == assignment_sha256)
                );
            }
        }
        let JournalEvent::VerifierVerdict {
            evaluation,
            accepted,
            ..
        } = entry.event
        else {
            continue;
        };
        assert!(accepted);
        let JournalEvent::DeterministicEvaluation {
            candidate,
            measurement,
        } = entries[evaluation].event
        else {
            panic!("verdict missing its evaluation")
        };
        let JournalEvent::Candidate { parameters, .. } = entries[candidate].event else {
            panic!("evaluation missing its candidate")
        };
        assert!(lab.bounds(entry.iteration == 2).contains(parameters));
        assert_eq!(
            mission.spec().metric.evaluate(parameters).unwrap(),
            measurement
        );
        let receipt = mission.artifact(store, candidate).unwrap();
        let bytes = sweep_receipt(parameters, &entries[candidate].sha256);
        assert_eq!(receipt.project, lab.project);
        assert_eq!(receipt.sha256, sha(&bytes));
        assert_eq!(
            store
                .publication(lab.project, &receipt.name, receipt.version)
                .unwrap(),
            (receipt.clone(), bytes)
        );
        for other in LABS.iter().filter(|o| o.project != lab.project) {
            assert_eq!(
                store
                    .publication(other.project, &receipt.name, receipt.version)
                    .unwrap_err()
                    .code,
                "publication_not_found"
            );
        }
        sweeps += 1;
    }
    assert_eq!(failures, [lab.transient.unwrap_or("research_cancelled")]);
    assert_eq!(sweeps, expected);
    let editions = store.publications_page(lab.project, None).unwrap();
    assert!(editions.next_after.is_none());
    assert_eq!(
        editions
            .editions
            .iter()
            .filter(|r| r.name.starts_with("rc-"))
            .count(),
        expected
    );
}

const STUDY: &str = "literature";
const DOI: &str = "10.5555/stress";

fn literature_store() -> (tempfile::TempDir, DesktopStore) {
    let dir = tempfile::tempdir().unwrap();
    let store = DesktopStore::open(&dir.path().join("lab/literature.db"), None).unwrap();
    store.create_project(STUDY, "Literature study").unwrap();
    (dir, store)
}

fn page_query(provider: LiteratureProvider, limit: usize, cursor: Option<&str>) -> PageQuery {
    PageQuery {
        provider: provider.adapter().name.into(),
        query: DOI.into(),
        limit,
        cursor: cursor.map(str::to_owned),
    }
}

#[tokio::test]
async fn uncached_searches_identify_each_missing_credential_without_publishing() {
    use LiteratureProvider::{OpenAlex, Pubmed, SemanticScholar, Unpaywall};
    let (_dir, store) = literature_store();
    let client = LiveClient::new(&NetworkPolicy::default()).unwrap();
    let token = CancellationToken::new();
    for credentials in [
        Credentials::default(),
        Credentials {
            contact_email: Some("missing-domain@".into()),
            openalex_key: Some("  ".into()),
            semantic_key: Some("\t".into()),
            ncbi_key: Some("optional-ncbi-key".into()),
        },
    ] {
        for (provider, setting) in [
            (OpenAlex, "OPENALEX_API_KEY"),
            (SemanticScholar, "SEMANTIC_SCHOLAR_API_KEY"),
            (Pubmed, "ATHENA_LITERATURE_EMAIL"),
            (Unpaywall, "ATHENA_LITERATURE_EMAIL"),
        ] {
            let input = page_query(provider, 1, None);
            let status = client
                .search(&store, STUDY, &input, &credentials, &token)
                .await
                .unwrap();
            assert!(
                matches!(&status, SearchStatus::PendingCredentials { provider, required }
                    if provider == &input.provider && *required == setting),
                "{provider:?}: {status:?}"
            );
        }
    }
    assert!(store
        .publications_page(STUDY, None)
        .unwrap()
        .editions
        .is_empty());
}

#[test]
fn literature_clients_pin_https_origins_and_reject_invalid_trust_roots() {
    use LiteratureProvider::*;
    for (provider, origin) in [
        (Crossref, "https://api.crossref.org"),
        (OpenAlex, "https://api.openalex.org"),
        (Pubmed, "https://eutils.ncbi.nlm.nih.gov"),
        (SemanticScholar, "https://api.semanticscholar.org"),
        (EuropePmc, "https://www.ebi.ac.uk"),
        (Unpaywall, "https://api.unpaywall.org"),
        (Arxiv, "https://export.arxiv.org"),
    ] {
        let url = reqwest::Url::parse(provider.adapter().endpoint).unwrap();
        assert_eq!(url.origin().ascii_serialization(), origin);
    }
    let dir = tempfile::tempdir().unwrap();
    let ca = dir.path().join("invalid.der");
    std::fs::write(&ca, b"invalid certificate").unwrap();
    let policy = NetworkPolicy::new(None, None, None, vec![ca]).unwrap();
    assert!(matches!(LiveClient::new(&policy), Err(e) if e.code == "invalid_extra_ca"));

    assert!(LiveClient::loopback("127.0.0.1:8080".parse().unwrap()).is_ok());
    for addr in [
        "127.0.0.1:0",
        "0.0.0.0:8080",
        "192.168.1.2:8080",
        "[fd00::1]:8080",
    ] {
        assert!(
            matches!(LiveClient::loopback(addr.parse().unwrap()), Err(e) if e.code == "invalid_research_evidence"),
            "{addr}"
        );
    }
}

#[test]
fn pdf_candidates_require_the_official_https_origin_and_matching_article() {
    let candidate = |location: &str| {
        let provider = LiteratureProvider::EuropePmc;
        let paper = provider.parse_record(&json!({
            "source": "MED", "id": "42", "pmcid": "PMC42", "title": "Fixture", "isOpenAccess": "Y",
            "fullTextUrlList": {"fullTextUrl": [{"documentStyle": "pdf", "availabilityCode": "OA", "url": location}]}
        })).unwrap();
        literature_pdf::candidate(provider.adapter().name, &paper)
    };
    for url in [
        "https://europepmc.org/articles/PMC42?pdf=render",
        "https://pmc.ncbi.nlm.nih.gov/articles/PMC42/pdf/study.pdf",
    ] {
        assert_eq!(candidate(url).unwrap().address(), url);
    }
    for url in [
        "http://europepmc.org/articles/PMC42?pdf=render",
        "https://192.168.1.2/articles/PMC42?pdf=render",
        "https://[fd00::1]/articles/PMC42?pdf=render",
        "https://europepmc.org.example.invalid/articles/PMC42?pdf=render",
        "https://reader@europepmc.org/articles/PMC42?pdf=render",
        "https://europepmc.org:8443/articles/PMC42?pdf=render",
        "https://pmc.ncbi.nlm.nih.gov/articles/PMC43/pdf/study.pdf",
    ] {
        assert!(candidate(url).is_none(), "{url}");
    }
}

#[tokio::test]
async fn pagination_checks_provider_cursor_and_page_size_boundaries_before_fetch() {
    use LiteratureProvider::{EuropePmc, OpenAlex, Pubmed, SemanticScholar, Unpaywall};
    let (_dir, store) = literature_store();
    let client = LiveClient::new(&NetworkPolicy::default()).unwrap();
    let token = CancellationToken::new();
    let credentials = Credentials::default();
    let max_cursor = "é".repeat(2048);
    let oversized = format!("{max_cursor}x");
    for (provider, limit, cursor) in [
        (OpenAlex, 0, None),
        (OpenAlex, 21, None),
        (OpenAlex, 1, Some(oversized.as_str())),
        (OpenAlex, 1, Some("next\npage")),
        (EuropePmc, 1, Some("")),
        (SemanticScholar, 1, Some("1000")),
        (Pubmed, 1, Some("10000")),
        (Pubmed, 1, Some("opaque")),
        (Unpaywall, 1, Some("1")),
    ] {
        let input = page_query(provider, limit, cursor);
        let error = client
            .search(&store, STUDY, &input, &credentials, &token)
            .await
            .unwrap_err();
        assert_eq!(
            error.code, "invalid_research_evidence",
            "{provider:?}, limit {limit}"
        );
    }
    for (provider, limit, cursor) in [
        (OpenAlex, 20, max_cursor.as_str()),
        (SemanticScholar, 1, "999"),
        (Pubmed, 20, "9999"),
    ] {
        let input = page_query(provider, limit, Some(cursor));
        assert!(matches!(
            client
                .search(&store, STUDY, &input, &credentials, &token)
                .await
                .unwrap(),
            SearchStatus::PendingCredentials { .. }
        ));
    }
}

// Seed the v1 on-disk cache with a one-record OpenAlex response.
fn publish_openalex_page(
    store: &DesktopStore,
    hour: u64,
    cursor: Option<&str>,
    next: Option<&str>,
    record: Value,
) -> PaperRef {
    let provider = LiteratureProvider::OpenAlex;
    let adapter = provider.adapter();
    let paper = provider.parse_record(&record).unwrap();
    let body =
        serde_json::to_vec(&json!({"meta": {"next_cursor": next}, "results": [record]})).unwrap();
    let page = Page {
        search: Search {
            provider: adapter.name.into(),
            query: DOI.into(),
            retrieved_unix: hour * 3600,
            papers: vec![paper],
        },
        cursor: cursor.map(str::to_owned),
        next: next.map(str::to_owned),
        responses: vec![live::ResponseDigest {
            endpoint: adapter.endpoint.into(),
            sha256: sha(&body),
        }],
    };
    let key =
        serde_json::to_vec(&(1, adapter.name, adapter.endpoint, DOI, 1, cursor, hour)).unwrap();
    let name = format!("literature-page-{}.json", sha(&key));
    let bytes = serde_json::to_vec(&page).unwrap();
    let receipt = store
        .publish(STUDY, &name, "application/json", None, &bytes)
        .unwrap();
    PaperRef {
        page: receipt,
        index: 0,
    }
}

#[tokio::test]
async fn cached_pagination_follows_the_opaque_cursor_to_a_distinct_final_page() {
    let (_dir, store) = literature_store();
    let client = LiveClient::new(&NetworkPolicy::default()).unwrap();
    let token = CancellationToken::new();
    const NEXT: &str = "opaque +/é=";
    let hour = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        / 3600;
    // Keep both lookups deterministic if the hour rolls over between requests.
    for bucket in [hour, hour + 1] {
        publish_openalex_page(
            &store,
            bucket,
            None,
            Some(NEXT),
            json!({"id":"W1", "display_name":"First"}),
        );
        publish_openalex_page(
            &store,
            bucket,
            Some(NEXT),
            None,
            json!({"id":"W2", "display_name":"Second"}),
        );
    }
    let mut input = page_query(LiteratureProvider::OpenAlex, 1, None);
    for (id, next) in [("W1", Some(NEXT)), ("W2", None)] {
        let status = client
            .search(&store, STUDY, &input, &Credentials::default(), &token)
            .await
            .unwrap();
        let SearchStatus::Ready {
            receipt,
            cached: true,
            page,
        } = status
        else {
            panic!("expected cached page for cursor {:?}", input.cursor);
        };
        assert_eq!(page.cursor, input.cursor);
        assert_eq!(page.next.as_deref(), next);
        assert_eq!(page.search.papers[0].id, id);
        let (_, bytes) = store
            .publication(STUDY, &receipt.name, receipt.version)
            .unwrap();
        assert_eq!(receipt.sha256, sha(&bytes));
        input.cursor = page.next;
    }
}

#[test]
fn source_passages_authenticate_pdf_transcript_and_exact_utf8_byte_ranges() {
    let (_dir, store) = literature_store();
    let paper = publish_openalex_page(
        &store,
        0,
        None,
        None,
        json!({"id":"W1", "display_name":"Study"}),
    );
    let pdf_bytes = include_bytes!(
        "../../../athena-backend-handoff/athena-codex-ui/assets/sample-research-note.pdf"
    );
    let pdf = store
        .publish(STUDY, "study.pdf", "application/pdf", None, pdf_bytes)
        .unwrap();
    assert_eq!(pdf.sha256, sha(pdf_bytes));
    let quote = "μ界🧪";
    let prefix = " Résumé: ";
    let page = PdfPage {
        paper,
        pdf,
        page_number: 2,
        text: format!("{prefix}{quote} result"),
    };
    let transcript = live::save_pdf_page(&store, STUDY, &page).unwrap();
    assert_eq!(transcript.sha256, sha(&serde_json::to_vec(&page).unwrap()));
    let start = prefix.len();
    let end = start + quote.len();
    for (from, to, expected) in [
        (start, end, quote),
        (0, page.text.len(), page.text.as_str()),
    ] {
        let passage = live::source_passage(&store, STUDY, &transcript, from, to).unwrap();
        assert_eq!((passage.start_byte, passage.end_byte), (from, to));
        assert_eq!(passage.quote, expected);
        assert_eq!(passage.quote_sha256, sha(expected.as_bytes()));
        assert_eq!(passage.paper.page, page.paper.page);
        assert_eq!(passage.paper.index, page.paper.index);
        assert_eq!(passage.pdf, page.pdf);
        assert_eq!(passage.transcript, transcript);
        assert_eq!(passage.page_number, 2);
    }
    for (from, to) in [
        (start + 1, end),
        (start, end - 1),
        (start, start),
        (end, start),
        (0, 1),
        (start, page.text.len() + 1),
    ] {
        let error = live::source_passage(&store, STUDY, &transcript, from, to).unwrap_err();
        assert_eq!(error.code, "invalid_research_evidence", "{from}..{to}");
    }
    let mut wrong_digest = transcript;
    wrong_digest.sha256 = "0".repeat(64);
    assert_eq!(
        live::source_passage(&store, STUDY, &wrong_digest, start, end)
            .unwrap_err()
            .code,
        "invalid_research_evidence"
    );
}

#[test]
fn citation_exports_keep_delimiters_quotes_and_newlines_inside_their_fields() {
    let (_dir, store) = literature_store();
    let family = r#"Ng{Lab}\Q "A""#;
    let given = "Ada\nM.";
    let paper = publish_openalex_page(
        &store,
        0,
        None,
        None,
        json!({
            "id": "W1", "doi": DOI, "publication_year": 2025,
            "display_name": "Trial }\n{phase} \"B\" \\gain",
            "authorships": [{"author": {"display_name": format!("{family}, {given}")}}]
        }),
    );
    let citation = live::export_citation(&store, STUDY, &paper).unwrap();
    assert_eq!(
        citation.bibtex,
        r#"@misc{athena1,
  title = {Trial \} \{phase\} "B" \textbackslash{}gain},
  author = {Ng\{Lab\}\textbackslash{}Q "A", Ada M.},
  year = {2025},
  doi = {10.5555/stress}
}

"#
    );
    let wire = serde_json::to_vec(&citation.csl_json).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&wire).unwrap(),
        json!([{
            "type": "article", "id": DOI, "DOI": DOI, "issued": {"date-parts": [[2025]]},
            "title": r#"Trial } {phase} "B" \gain"#, "author": [{"family": family, "given": given}]
        }])
    );
}
