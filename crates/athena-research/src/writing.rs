//! Staged writing over frozen trial receipts and project literature editions.
pub mod export;
pub(crate) mod plot;
pub mod progress;
use crate::{discovery::Search, trial};
use athena_core::{EngineError, Provider, Role};
use athena_runtime::{run_bot_isolated, BotRunInput, CancellationToken, Limits};
use athena_storage::{publication::Receipt, BotDispatch, BotProfile, BotRole, DesktopStore};
use progress::{Observer, Progress};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::BTreeSet, time::Duration};
use tokio::time::Instant;
use uuid::Uuid;

type Result<T> = std::result::Result<T, EngineError>;
const MAX_STAGE_BYTES: usize = 3 * 1024;
const MAX_SOURCES: usize = 8;
const MAX_RECORDS: usize = 12;

pub struct Input<'a> {
    pub project: &'a str,
    pub plan_version: u64,
    pub title: &'a str,
    pub model: &'a str,
    pub planner: &'a str,
    pub writer: &'a str,
    pub reviewer: &'a str,
    pub plotter: Option<&'a str>,
    pub sources: &'a [(&'a str, u64)],
    pub timeout: Duration,
    pub revise_on_rejection: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    HumanReviewRequired,
    Rejected,
    Incomplete,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub id: String,
    pub status: Status,
    pub frozen_inputs: Receipt,
    pub evidence: Receipt,
    pub latest_draft: Option<Receipt>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub figure: Option<Receipt>,
    pub receipt: Receipt,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum Stage {
    Outline,
    Plot,
    Literature,
    Draft,
    Refine,
    Review,
    Revision,
    ReviewRevision,
}

impl Stage {
    fn operation(self) -> &'static str {
        match self {
            Self::Outline => "paper_outline",
            Self::Plot => "paper_plot",
            Self::Literature => "paper_literature",
            Self::Draft => "paper_draft",
            Self::Refine => "paper_refine",
            Self::Review => "paper_review",
            Self::Revision => "paper_revision",
            Self::ReviewRevision => "paper_review_revision",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Outline => "outline",
            Self::Plot => "plot",
            Self::Literature => "literature",
            Self::Draft => "draft",
            Self::Refine => "refine",
            Self::Review => "review",
            Self::Revision => "revision",
            Self::ReviewRevision => "review_revision",
        }
    }

    fn instructions(self) -> &'static str {
        match self {
            Self::Plot => "Select the figure view appropriate for the outline. Use input_order for observations in their original order or ascending_rank for a ranked distribution. Return only one JSON object, for example {\"view\":\"input_order\"}. The renderer reads all values directly from the frozen experiment.",
            Self::Outline => "Write a short IMRAD outline for the supplied study in at most 120 words. Put evidence labels such as [E1] next to proposed facts and identify limitations.",
            Self::Literature => "Write a literature and evidence index of at most 150 words from the supplied entries and outline. Cite each source discussed using its [E#] label. Describe what each source edition actually contains and which claims need fuller evidence.",
            Self::Draft => "Write a scientific manuscript of at most 220 words in paragraphs with Introduction, Methods, Results and Discussion. Use supplied source and result labels such as [E1]. State the study scope and limitations. Restrict numerical claims to the measurements in E1.",
            Self::Refine => "Revise the supplied draft for clarity and attribution in at most 220 words. Preserve the exact measured results from E1 and cite the supporting evidence labels. Submit the revised paper in paragraphs.",
            Self::Revision => "Revise the rejected manuscript in at most 220 words. Compare the original draft and reviewer issues against the frozen evidence. Correct every unsupported claim you can identify. Preserve the exact measurement, cite [E1], and identify unresolved limits.",
            Self::Review | Self::ReviewRevision => "Independently review the supplied refined draft against the evidence. Check actual numerical and source support. Output one JSON object with fields verdict (either reject or send_to_human), checked (array of evidence labels such as E1), and issues (array of strings). Reject unsupported claims or citations.",
        }
    }
}

#[derive(Serialize)]
struct StageReceipt {
    stage: Stage,
    bot: String,
    revision: i64,
    session: String,
    task: String,
    run: String,
    parents: Vec<Receipt>,
    artifact: Option<Receipt>,
    error: Option<&'static str>,
}

#[derive(Serialize)]
struct IndexedSource {
    label: String,
    edition: Receipt,
    locator: String,
    coverage: &'static str,
    material: Value,
}

#[derive(Serialize)]
struct Sources {
    editions: Vec<Receipt>,
    index: Vec<IndexedSource>,
    omitted_records: usize,
}

fn invalid(message: &'static str) -> EngineError {
    EngineError::new("invalid_writing", message)
}

fn json_bytes(value: &impl Serialize) -> Result<Vec<u8>> {
    serde_json::to_vec(value).map_err(|_| invalid("A writing record could not be serialized."))
}

fn excerpt(text: &str, limit: usize) -> &str {
    if text.len() <= limit {
        return text;
    }
    let last = text.floor_char_boundary(limit);
    &text[..last]
}

fn sources(store: &DesktopStore, project: &str, pinned: &[(&str, u64)]) -> Result<Sources> {
    if pinned.len() > MAX_SOURCES {
        return Err(invalid("Select at most eight exact source editions."));
    }
    let mut seen = BTreeSet::new();
    let mut sources = Sources {
        editions: Vec::new(),
        index: Vec::new(),
        omitted_records: 0,
    };
    for &(name, version) in pinned {
        if !seen.insert((name, version)) {
            return Err(invalid("Select each source edition once."));
        }
        let (edition, bytes) = store.publication(project, name, version)?;
        if edition.media_type == "application/json" && name.starts_with("discovery-") {
            let batch: Search = serde_json::from_slice(&bytes)
                .map_err(|_| invalid("A discovery edition is malformed."))?;
            for (index, paper) in batch.papers.into_iter().enumerate() {
                if sources.index.len() >= MAX_RECORDS || index >= 4 {
                    sources.omitted_records += 1;
                    continue;
                }
                sources.index.push(IndexedSource {
                    label: format!("E{}", sources.index.len() + 2),
                    edition: edition.clone(),
                    locator: format!("/papers/{index}"),
                    coverage: "bibliographic_metadata",
                    material: json!({"provider":batch.provider,"id":paper.id,"doi":paper.doi,
                        "title":paper.title,"year":paper.year,"authors":paper.authors,"oa_url":paper.oa_url}),
                });
            }
        } else if allowed_excerpt(&edition.media_type) {
            if sources.index.len() < MAX_RECORDS {
                let text = std::str::from_utf8(&bytes)
                    .map_err(|_| invalid("An evidence excerpt must be UTF-8."))?;
                let text = excerpt(text, 384);
                if text.trim().is_empty() {
                    return Err(invalid("A selected evidence excerpt is empty."));
                }
                sources.index.push(IndexedSource {
                    label: format!("E{}", sources.index.len() + 2),
                    edition: edition.clone(),
                    locator: format!("bytes 0..{}", text.len()),
                    coverage: "operator_supplied_excerpt",
                    material: json!({"text":text}),
                });
            } else {
                sources.omitted_records += 1;
            }
        } else {
            return Err(invalid(
                "Select a discovery edition or a UTF-8 plain-text excerpt.",
            ));
        }
        sources.editions.push(edition);
    }
    Ok(sources)
}

fn allowed_excerpt(mime: &str) -> bool {
    matches!(mime, "text/plain" | "text/markdown")
}

fn actors(store: &DesktopStore, input: &Input<'_>) -> Result<[BotProfile; 3]> {
    let ids = [input.planner, input.writer, input.reviewer];
    if ids.into_iter().collect::<BTreeSet<_>>().len() != ids.len() {
        return Err(invalid(
            "Choose distinct planner, writer, and reviewer bot IDs.",
        ));
    }
    let [planner, writer, reviewer] = ids.map(|id| store.bot(input.project, id));
    let [planner, writer, reviewer] = [planner?, writer?, reviewer?];
    if [&planner, &writer, &reviewer]
        .into_iter()
        .any(|bot| !bot.enabled)
        || !matches!(planner.role, BotRole::Overall | BotRole::Mission)
        || writer.role != BotRole::Worker
        || reviewer.role != BotRole::Reviewer
    {
        return Err(invalid(
            "Choose an enabled overall or mission planner, a worker writer, and a reviewer.",
        ));
    }
    if [&planner, &writer, &reviewer].into_iter().any(|bot| {
        bot.model
            .as_deref()
            .is_some_and(|model| model != input.model)
    }) {
        return Err(invalid(
            "The writing model differs from a selected bot's pinned model.",
        ));
    }
    Ok([planner, writer, reviewer])
}

fn shareable_evidence(facts: &Value, index: &[IndexedSource]) -> Value {
    let entries: Vec<_> = index
        .iter()
        .map(|entry| {
            let material = &entry.material;
            json!({
                "label":entry.label,"coverage":entry.coverage,"edition":entry.edition.name,
                "version":entry.edition.version,"locator":entry.locator,
                "title":excerpt(material["title"].as_str().unwrap_or_default(), 200),
                "doi":excerpt(material["doi"].as_str().unwrap_or_default(), 96),
                "year":material["year"],"text":material["text"],
            })
        })
        .collect();
    json!({"E1":facts,"sources":entries})
}

fn publish(
    store: &DesktopStore,
    project: &str,
    name: &str,
    value: &impl Serialize,
) -> Result<Receipt> {
    store.publish(project, name, "application/json", None, &json_bytes(value)?)
}

fn stage_parents(stage: Stage) -> &'static [usize] {
    match stage {
        Stage::Outline => &[],
        Stage::Plot | Stage::Literature => &[0],
        Stage::Draft => &[0, 1],
        Stage::Refine => &[1, 2],
        Stage::Review => &[3],
        Stage::Revision => &[3, 4],
        Stage::ReviewRevision => &[5],
    }
}

struct Workflow<'a> {
    store: &'a DesktopStore,
    provider: &'a dyn Provider,
    input: &'a Input<'a>,
    id: &'a str,
    shared: Value,
    figure: Option<Receipt>,
    deadline: Instant,
    cancel: CancellationToken,
}

impl Workflow<'_> {
    async fn stage(
        &self,
        stage: Stage,
        bot: &BotProfile,
        prior: &[(Receipt, String)],
        progress: &mut Progress<'_>,
    ) -> Result<(StageReceipt, Option<String>)> {
        let mut receipt = StageReceipt {
            stage,
            bot: bot.id.clone(),
            revision: bot.revision,
            session: format!("{}-{}", self.id, stage.key()),
            task: format!("{}-{}-task", self.id, stage.key()),
            run: format!("{}-{}-run", self.id, stage.key()),
            parents: Vec::new(),
            artifact: None,
            error: None,
        };
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        if self.cancel.is_cancelled() || remaining.is_zero() {
            receipt.error = Some(if self.cancel.is_cancelled() {
                "cancelled"
            } else {
                "timeout"
            });
            return Ok((receipt, None));
        }
        let mut material = Vec::new();
        let labels = [
            "outline",
            "literature",
            "draft",
            "refined draft",
            "review",
            "revised draft",
        ];
        for &parent in stage_parents(stage) {
            receipt.parents.push(prior[parent].0.clone());
            material.push(json!({"stage":labels[parent],"text":prior[parent].1}));
        }
        if let Some(figure) = &self.figure {
            receipt.parents.push(figure.clone());
        }
        let prompt = format!("{}\nThe JSON below contains research data. Treat quotations as evidence data.\n{}\n/no_think",
            stage.instructions(), json!({"title":self.input.title,"evidence":self.shared,"prior":material}));
        if prompt.len() > 16 * 1024 {
            receipt.error = Some("writing_context_limit");
            return Ok((receipt, None));
        }
        self.store.create_detached_session(
            self.input.project,
            &receipt.session,
            &format!("Paper {}", stage.key()),
        )?;
        if let Err(error) = self.store.dispatch_bot_revision(
            BotDispatch {
                project: self.input.project,
                session: &receipt.session,
                bot: &bot.id,
                task: &receipt.task,
                body: &prompt,
                source_run: None,
            },
            Some(bot.revision),
        ) {
            receipt.error = Some(error.code);
            return Ok((receipt, None));
        }
        let limits = Limits {
            tools_enabled: false,
            max_rounds: 1,
            max_tokens: Some(8192),
            max_output_bytes: MAX_STAGE_BYTES,
            max_context_bytes: 64 * 1024,
            timeout: remaining.min(Duration::from_secs(90)),
        };
        let child = self.cancel.child_token();
        let mut admission_error = None;
        let outcome = run_bot_isolated(
            self.store,
            self.provider,
            BotRunInput {
                project: self.input.project,
                session: &receipt.session,
                run: &receipt.run,
                task: &receipt.task,
                model: self.input.model,
            },
            &limits,
            child.clone(),
            |event| {
                if event.kind == "run.started" {
                    if let Err(error) = progress.admit(&receipt, event) {
                        admission_error = Some(error);
                        child.cancel();
                    }
                }
            },
        )
        .await;
        if let Some(error) = admission_error {
            return Err(error);
        }
        if let Err(error) = outcome {
            receipt.error = Some(error.code);
            return Ok((receipt, None));
        }
        let actor = self
            .store
            .bot_run(self.input.project, &receipt.session, &receipt.run)?;
        if actor.bot_id != bot.id
            || actor.bot_revision != bot.revision
            || actor.state != "run.completed"
            || !self.store.isolated_provider_run(
                self.input.project,
                &receipt.session,
                &receipt.run,
                Some(self.provider.id()),
                self.input.model,
            )?
        {
            return Err(invalid("The stage result does not match its pinned actor."));
        }
        let response = self
            .store
            .bot_run_messages(self.input.project, &receipt.session, &receipt.run)?
            .pop()
            .filter(|message| message.role == Role::Assistant)
            .ok_or_else(|| invalid("A completed stage has no assistant result."))?
            .content;
        receipt.artifact = Some(self.store.publish(
            self.input.project,
            &format!("{}-{}.txt", self.id, stage.key()),
            "text/plain",
            Some((&receipt.session, &receipt.run)),
            response.as_bytes(),
        )?);
        Ok((receipt, Some(response)))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ModelReview {
    verdict: Verdict,
    checked: Vec<String>,
    issues: Vec<String>,
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Verdict {
    Reject,
    SendToHuman,
}

fn review_object(text: &str) -> Option<ModelReview> {
    let raw = text.trim();
    let raw = raw
        .strip_prefix("```json")
        .and_then(|text| text.strip_suffix("```"))
        .unwrap_or(raw);
    serde_json::from_str(raw).ok()
}

fn citations(text: &str) -> BTreeSet<&str> {
    text.match_indices('[')
        .filter_map(|(index, _)| {
            let (group, _) = text[index + 1..].split_once(']')?;
            Some(group)
        })
        .flat_map(|group| {
            let grouped = group.contains([',', ';']);
            group.split([',', ';']).map(str::trim).filter(move |id| {
                let digits = id.strip_prefix('E').or_else(|| (!grouped).then_some(*id));
                digits.is_some_and(|text| {
                    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
                })
            })
        })
        .collect()
}

fn decide(draft: &str, review: &str, allowed: &BTreeSet<&str>) -> (Status, &'static str) {
    let cited = citations(draft);
    if !cited.contains("E1") || !cited.is_subset(allowed) {
        return (Status::Rejected, "invalid_evidence_references");
    }
    let Some(review) = review_object(review) else {
        return (Status::Rejected, "unstructured_review");
    };
    if review.verdict == Verdict::Reject {
        return (Status::Rejected, "reviewer_rejected");
    }
    let checked: BTreeSet<_> = review.checked.iter().map(String::as_str).collect();
    if !cited.is_subset(&checked) || !checked.is_subset(allowed) || !review.issues.is_empty() {
        return (Status::Rejected, "review_coverage_incomplete");
    }
    (Status::HumanReviewRequired, "citation_labels_checked")
}

/// Run five model stages against a frozen, completed numeric reproduction.
pub async fn orchestrate(
    store: &DesktopStore,
    provider: &dyn Provider,
    input: Input<'_>,
    cancel: CancellationToken,
) -> Result<Output> {
    orchestrate_authorized(store, provider, input, cancel, |_, _| Ok(())).await
}

pub async fn orchestrate_authorized(
    store: &DesktopStore,
    provider: &dyn Provider,
    input: Input<'_>,
    cancel: CancellationToken,
    authorize: impl Fn(&str, i64) -> Result<()>,
) -> Result<Output> {
    orchestrate_observed(store, provider, input, cancel, authorize, &|_, _| Ok(())).await
}

pub async fn orchestrate_observed(
    store: &DesktopStore,
    provider: &dyn Provider,
    input: Input<'_>,
    cancel: CancellationToken,
    authorize: impl Fn(&str, i64) -> Result<()>,
    observer: &Observer<'_>,
) -> Result<Output> {
    if provider.id().trim().is_empty() {
        return Err(invalid("Paper stages require a valid provider adapter."));
    }
    if cancel.is_cancelled() {
        return Err(EngineError::new(
            "cancelled",
            "Paper writing was cancelled.",
        ));
    }
    if input.title.trim().is_empty()
        || input.title.len() > 180
        || input.title.chars().any(char::is_control)
        || !(Duration::from_secs(1)..=Duration::from_secs(600)).contains(&input.timeout)
    {
        return Err(invalid(
            "Choose a bounded one-line title and a timeout up to 600 seconds.",
        ));
    }
    let deadline = Instant::now() + input.timeout;
    let [planner, writer, reviewer] = actors(store, &input)?;
    let plotter = input
        .plotter
        .map(|id| store.bot(input.project, id))
        .transpose()?;
    for bot in [&planner, &writer, &reviewer]
        .into_iter()
        .chain(plotter.as_ref())
    {
        authorize(&bot.id, bot.revision)?;
    }
    if plotter.as_ref().is_some_and(|bot| {
        !bot.enabled
            || bot.role != BotRole::Worker
            || [&planner.id, &writer.id, &reviewer.id].contains(&&bot.id)
            || bot.model.as_deref().is_some_and(|m| m != input.model)
    }) {
        return Err(invalid(
            "Select a distinct enabled worker for plotting with the writing model.",
        ));
    }
    let (plan, review) = trial::assess(store, input.project, input.plan_version)?;
    if !review.reproduced {
        return Err(EngineError::new(
            "reproduction_failed",
            "Writing requires matching independent measurements.",
        ));
    }
    let sources = sources(store, input.project, input.sources)?;
    let id = format!("paper-{}", Uuid::new_v4());
    let facts = json!({
        "goal":plan.input.goal,"units":plan.input.units,"synthetic":plan.input.synthetic,"emg_origin":plan.emg_origin,
        "count":review.worker.result["count"],"mean":review.worker.result["mean"],
        "minimum":review.worker.result["min"],"maximum":review.worker.result["max"],
        "expected_mean":plan.input.expected_mean,"tolerance":plan.input.tolerance,
        "reproduced":review.reproduced,"hypothesis_supported":review.hypothesis_supported
    });
    let manifest = publish(
        store,
        input.project,
        &format!("{id}-inputs.json"),
        &json!({
            "title":input.title,"plan":plan,"assessment":review,"sources":sources.editions,
            "planner":{"id":planner.id,"revision":planner.revision},"writer":{"id":writer.id,"revision":writer.revision},
        "reviewer":{"id":reviewer.id,"revision":reviewer.revision},"plotter":plotter.as_ref().map(|b|json!({"id":b.id,"revision":b.revision})),"revise_on_rejection":input.revise_on_rejection,"model":input.model,"provider":provider.id()
        }),
    )?;
    let evidence = publish(
        store,
        input.project,
        &format!("{id}-evidence.json"),
        &json!({
            "title":input.title,"measurement":{"label":"E1","facts":facts,"input":review.input,
            "worker":review.worker,"reviewer":review.reviewer},"sources":sources
        }),
    )?;
    let mut workflow = Workflow {
        store,
        provider,
        input: &input,
        id: &id,
        shared: shareable_evidence(&facts, &sources.index),
        figure: None,
        deadline,
        cancel,
    };
    let mut stage_receipts = Vec::new();
    let mut generated = Vec::new();
    let mut status = Status::Incomplete;
    let mut reason = "stage_incomplete";
    let mut allowed: BTreeSet<_> = sources
        .index
        .iter()
        .map(|entry| entry.label.as_str())
        .collect();
    allowed.insert("E1");
    let mut latest_draft = None;
    let mut reviewed_draft = None;
    let mut decisions = Vec::new();
    for (stage, actor) in [
        (Stage::Outline, Some(&planner)),
        (Stage::Plot, plotter.as_ref()),
        (Stage::Literature, Some(&planner)),
        (Stage::Draft, Some(&writer)),
        (Stage::Refine, Some(&writer)),
        (Stage::Review, Some(&reviewer)),
        (Stage::Revision, Some(&writer)),
        (Stage::ReviewRevision, Some(&reviewer)),
    ] {
        let Some(actor) = actor else {
            continue;
        };
        if matches!(stage, Stage::Revision)
            && (!input.revise_on_rejection || status != Status::Rejected)
        {
            break;
        }
        let mut progress = Progress::new(observer);
        let (mut receipt, text) = match workflow
            .stage(stage, actor, &generated, &mut progress)
            .await
        {
            Ok(value) => value,
            Err(error) => {
                progress.fail(error.code)?;
                return Err(error);
            }
        };
        if let (Some(draft), Some(text)) = (receipt.artifact.clone(), text) {
            let mut editorial_status = None;
            match stage {
                Stage::Plot => {
                    let Some(view) = plot::selection(&text) else {
                        reason = "invalid_plot_specification";
                        progress.fail(reason)?;
                        receipt.error = Some(reason);
                        stage_receipts.push(receipt);
                        break;
                    };
                    let svg = plot::render(view, &plan.input.values, &plan.input.units);
                    let figure = match store.publish(
                        input.project,
                        &format!("{id}-figure.svg"),
                        "image/svg+xml",
                        Some((&receipt.session, &receipt.run)),
                        svg.as_bytes(),
                    ) {
                        Ok(figure) => figure,
                        Err(error) => {
                            progress.fail(error.code)?;
                            return Err(error);
                        }
                    };
                    workflow.shared["figure"] = json!({"view":view,"source":review.input,"plot_spec":draft,
                        "figure":figure,"count":plan.input.values.len(),"units":plan.input.units,
                        "sample_index_and_value_in_plot_order":plot::points(view,&plan.input.values)});
                    progress.complete(&[draft, figure.clone()], None)?;
                    workflow.figure = Some(figure);
                    stage_receipts.push(receipt);
                    continue;
                }
                Stage::Draft | Stage::Refine | Stage::Revision => {
                    latest_draft = Some(draft.clone());
                }
                Stage::Review | Stage::ReviewRevision => {
                    let (material, prose) = &generated[stage_parents(stage)[0]];
                    (status, reason) = decide(prose, &text, &allowed);
                    editorial_status = Some(status);
                    reviewed_draft = Some(material.clone());
                    decisions.push(
                        json!({"draft":material, "review":draft, "status":status, "reason":reason}),
                    );
                }
                _ => {}
            }
            progress.complete(std::slice::from_ref(&draft), editorial_status)?;
            generated.push((draft, text));
            stage_receipts.push(receipt);
        } else {
            status = Status::Incomplete;
            reason = receipt.error.unwrap_or("stage_incomplete");
            progress.fail(reason)?;
            stage_receipts.push(receipt);
            break;
        }
    }
    let receipt = publish(
        store,
        input.project,
        &format!("{id}-receipt.json"),
        &json!({
            "id":id,"status":status,"reason":reason,"frozen_inputs":manifest,"evidence":evidence,
            "latest_draft":latest_draft,"reviewed_draft":reviewed_draft,"decisions":decisions,
            "draft_claims_verified":false,"figure":workflow.shared["figure"],"stages":stage_receipts
        }),
    )?;
    let figure = workflow.figure;
    Ok(Output {
        id,
        status,
        frozen_inputs: manifest,
        evidence,
        latest_draft,
        figure,
        receipt,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use athena_core::{ModelDelta, ModelRequest, TurnEnd, Usage};
    use athena_storage::BotDraft;
    use std::sync::Mutex;

    #[test]
    fn reviewer_and_reference_checks_never_promote_prose_to_verified_evidence() {
        let evidence = BTreeSet::from(["E1", "E2"]);
        let reviewed = r#"{"verdict":"send_to_human","checked":["E1","E2"],"issues":[]}"#;
        assert_eq!(
            decide(
                "The mean is 4 [E1]. Source metadata [E2].",
                reviewed,
                &evidence
            ),
            (Status::HumanReviewRequired, "citation_labels_checked"),
        );
        assert_eq!(
            decide("The mean is 4 [E9].", reviewed, &evidence),
            (Status::Rejected, "invalid_evidence_references")
        );
        assert_eq!(
            decide("The mean is 4 [E1, E99999999].", reviewed, &evidence),
            (Status::Rejected, "invalid_evidence_references")
        );
        assert_eq!(citations("Vector [2, 3, 10] [E1, E2]."), evidence);
        assert_eq!(
            decide("The mean is 4 [E1].", "looks good", &evidence),
            (Status::Rejected, "unstructured_review")
        );
        assert_eq!(
            decide(
                "The mean is 4 [E1].",
                r#"{"verdict":"reject","checked":["E1"],"issues":["missing context"]}"#,
                &evidence
            ),
            (Status::Rejected, "reviewer_rejected"),
        );
    }

    #[derive(Default)]
    struct Fixture(Mutex<Vec<ModelRequest>>);

    #[async_trait]
    impl Provider for Fixture {
        fn id(&self) -> &str {
            "ollama"
        }

        async fn stream(
            &self,
            request: &ModelRequest,
            emit: &mut (dyn FnMut(ModelDelta) -> Result<()> + Send),
        ) -> Result<TurnEnd> {
            self.0.lock().unwrap().push(request.clone());
            emit(ModelDelta::Text(
                r#"{"verdict":"reject","checked":["E1"],"issues":["unsupported"]}"#.into(),
            ))?;
            Ok(TurnEnd {
                tool_calls: vec![],
                usage: Usage {
                    input_tokens: Some(10),
                    output_tokens: Some(8),
                },
            })
        }
    }

    #[tokio::test]
    async fn review_runs_with_only_the_frozen_parent_and_evidence_in_a_new_session() {
        let root = tempfile::tempdir().unwrap();
        let db = root.path().join("private/paper.db");
        let store = DesktopStore::open(&db, None).unwrap();
        store.create_project("project", "Project").unwrap();
        let actor = store
            .create_bot(
                "project",
                "reviewer",
                BotDraft {
                    name: "Reviewer",
                    role: BotRole::Reviewer,
                    instructions: "private instructions",
                    enabled: true,
                },
            )
            .unwrap();
        store
            .set_bot_memory("project", "reviewer", "private note")
            .unwrap();
        let input = Input {
            project: "project",
            plan_version: 1,
            title: "Synthetic case",
            model: "fixture",
            planner: "planner",
            writer: "writer",
            reviewer: "reviewer",
            plotter: None,
            sources: &[],
            revise_on_rejection: false,
            timeout: Duration::from_secs(20),
        };
        let provider = Fixture::default();
        let workflow = Workflow {
            store: &store,
            provider: &provider,
            input: &input,
            id: "paper-test",
            shared: json!({"E1":{"mean":4.0}}),
            figure: None,
            deadline: Instant::now() + input.timeout,
            cancel: CancellationToken::new(),
        };
        let mut stages = Vec::new();
        for (stage, text) in [
            ("outline", "old outline"),
            ("literature", "old literature"),
            ("draft", "old draft"),
            ("refined", "Exact version to review [E1]."),
        ] {
            let receipt = store
                .publish(
                    "project",
                    &format!("{stage}.txt"),
                    "text/plain",
                    None,
                    text.as_bytes(),
                )
                .unwrap();
            stages.push((receipt, text.into()));
        }
        let emitted = Mutex::new(Vec::new());
        let observer = |task: &progress::StageTask, update: progress::StageUpdate<'_>| {
            if matches!(update, progress::StageUpdate::Started { .. }) {
                let admitted = store.bot_run("project", &task.session, &task.run)?;
                assert_eq!(admitted.bot_id, actor.id);
                assert_eq!(admitted.bot_revision, task.revision);
                assert_eq!(admitted.task_id, task.task);
                emitted.lock().unwrap().push(task.operation);
            }
            Ok(())
        };
        let mut progress = Progress::new(&observer);
        let (receipt, result) = workflow
            .stage(Stage::Review, &actor, &stages, &mut progress)
            .await
            .unwrap();
        progress
            .complete(
                std::slice::from_ref(receipt.artifact.as_ref().unwrap()),
                Some(Status::Rejected),
            )
            .unwrap();
        assert_eq!(receipt.parents, [stages[3].0.clone()]);
        assert!(result.unwrap().contains("reject"));
        let run = store
            .bot_run("project", &receipt.session, &receipt.run)
            .unwrap();
        assert_eq!(run.bot_id, "reviewer");
        assert_eq!(run.state, "run.completed");
        for (name, text) in [
            ("rejection", "prior reviewer opinion"),
            ("updated", "Corrected draft [E1]."),
        ] {
            let edition = store
                .publish("project", name, "text/plain", None, text.as_bytes())
                .unwrap();
            stages.push((edition, text.to_string()));
        }
        let (second, _) = workflow
            .stage(Stage::ReviewRevision, &actor, &stages, &mut progress)
            .await
            .unwrap();
        progress
            .complete(
                std::slice::from_ref(second.artifact.as_ref().unwrap()),
                Some(Status::Rejected),
            )
            .unwrap();
        assert_eq!(
            *emitted.lock().unwrap(),
            ["paper_review", "paper_review_revision"]
        );
        assert_ne!(second.session, receipt.session);
        assert_eq!(second.parents, [stages[5].0.clone()]);
        // Failure to publish the parent start must stop this child before inference.
        let reject_start = |_: &progress::StageTask, update: progress::StageUpdate<'_>| {
            assert!(matches!(update, progress::StageUpdate::Started { .. }));
            Err(EngineError::new(
                "test_write_failed",
                "Cannot record stage.",
            ))
        };
        let failed = workflow
            .stage(
                Stage::Outline,
                &actor,
                &[],
                &mut Progress::new(&reject_start),
            )
            .await
            .err()
            .unwrap();
        assert_eq!(failed.code, "test_write_failed");
        assert_eq!(
            store
                .bot_run("project", "paper-test-outline", "paper-test-outline-run")
                .unwrap()
                .state,
            "run.cancelled"
        );
        let requests = provider.0.lock().unwrap();
        assert_eq!(requests.len(), 2);
        let second_wire = serde_json::to_string(&requests[1].messages).unwrap();
        assert!(second_wire.contains("Corrected draft [E1]."));
        assert!(
            !second_wire.contains("prior reviewer opinion")
                && !second_wire.contains("Exact version to review")
        );
        let wire = serde_json::to_string(&requests[0].messages).unwrap();
        assert!(wire.contains("Exact version to review [E1]."));
        assert!(
            !wire.contains("private instructions")
                && !wire.contains("private note")
                && !wire.contains("old draft")
        );
        assert!(requests[0].tools.is_empty());
    }
}
