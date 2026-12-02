//! Reopen a completed writing decision and export its exact unverified prose.
use super::{decide, plot, Status};
use crate::{manuscript, trial};
use athena_core::{EngineError, Role};
use athena_storage::{publication::Receipt, BotRole, DesktopStore};
use serde::Deserialize;
use serde_json::Value;
use std::{collections::BTreeSet, path::Path};

#[derive(Deserialize)]
struct Decision {
    draft: Receipt,
    review: Receipt,
    status: Status,
    reason: String,
}
#[derive(Deserialize)]
struct FinalRecord {
    id: String,
    status: Status,
    frozen_inputs: Receipt,
    evidence: Receipt,
    latest_draft: Receipt,
    reviewed_draft: Receipt,
    decisions: Vec<Decision>,
    draft_claims_verified: bool,
    figure: Option<Figure>,
}
#[derive(Deserialize)]
struct Actor {
    id: String,
    revision: i64,
}
#[derive(Deserialize)]
struct Frozen {
    title: String,
    model: String,
    provider: String,
    assessment: trial::Review,
    sources: Vec<Receipt>,
    writer: Actor,
    reviewer: Actor,
}
#[derive(Deserialize)]
struct Figure {
    view: plot::View,
    source: Receipt,
    figure: Receipt,
}

pub(crate) struct Draft {
    pub labels: Value,
    pub title: String,
    pub prose: String,
    pub status: Status,
    pub decision: String,
    pub receipt: Receipt,
    pub draft: Receipt,
    pub review: Receipt,
    pub review_text: String,
    pub evidence: Receipt,
    pub figure: Option<(plot::View, Receipt, Vec<u8>)>,
}

fn invalid() -> EngineError {
    EngineError::new("invalid_writing_export","A completed independent writing review with matching project, transcript and evidence is required.")
}

fn exact(store: &DesktopStore, project: &str, pin: &Receipt) -> Result<Vec<u8>, EngineError> {
    let (actual, bytes) = store.publication(project, &pin.name, pin.version)?;
    if actual != *pin {
        return Err(invalid());
    }
    Ok(bytes)
}

fn belongs_to_stage(pin: &Receipt, id: &str, stage: &str) -> bool {
    let session = format!("{id}-{stage}");
    pin.name == format!("{session}.txt")
        && pin.session.as_deref() == Some(&session)
        && pin.run.as_deref() == Some(format!("{session}-run").as_str())
        && pin.media_type == "text/plain"
}

fn model_text(
    store: &DesktopStore,
    project: &str,
    provider: &str,
    model: &str,
    pin: &Receipt,
    actor: &Actor,
    role: BotRole,
) -> Result<(String, String), EngineError> {
    let bytes = exact(store, project, pin)?;
    let session = pin.session.as_deref().ok_or_else(invalid)?;
    let run = pin.run.as_deref().ok_or_else(invalid)?;
    let who = store.bot_run(project, session, run)?;
    if who.bot_id != actor.id
        || who.bot_revision != actor.revision
        || who.role != role
        || !store.isolated_provider_run(project, session, run, Some(provider), model)?
    {
        return Err(invalid());
    }
    let messages = store.bot_run_messages(project, session, run)?;
    let [user, assistant] = messages.as_slice() else {
        return Err(invalid());
    };
    if user.role != Role::User
        || assistant.role != Role::Assistant
        || assistant.content.as_bytes() != bytes
    {
        return Err(invalid());
    }
    Ok((user.content.clone(), assistant.content.clone()))
}

pub fn render(
    store: &DesktopStore,
    project: &str,
    name: &str,
    version: u64,
    parent: &Path,
    compile: bool,
) -> Result<manuscript::Rendered, EngineError> {
    render_checked(
        store,
        project,
        name,
        version,
        parent,
        manuscript::RenderOptions {
            compile,
            check: &|| Ok(()),
        },
    )
}

fn render_checked(
    store: &DesktopStore,
    project: &str,
    name: &str,
    version: u64,
    parent: &Path,
    options: manuscript::RenderOptions<'_>,
) -> Result<manuscript::Rendered, EngineError> {
    (options.check)()?;
    let (receipt, bytes) = store.publication(project, name, version)?;
    let record: FinalRecord = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    let id = &record.id;
    if id
        .strip_prefix("paper-")
        .and_then(|s| uuid::Uuid::parse_str(s).ok())
        .is_none()
        || name != format!("{id}-receipt.json")
        || record.frozen_inputs.name != format!("{id}-inputs.json")
        || record.evidence.name != format!("{id}-evidence.json")
        || record.draft_claims_verified
        || record.latest_draft != record.reviewed_draft
        || record.decisions.len() > 2
    {
        return Err(invalid());
    }
    let decision = record.decisions.last().ok_or_else(invalid)?;
    if decision.draft != record.latest_draft || decision.status != record.status {
        return Err(invalid());
    }
    let (writing_stage, review_stage) = if record.decisions.len() == 1 {
        ("refine", "review")
    } else {
        ("revision", "review_revision")
    };
    if !belongs_to_stage(&decision.draft, id, writing_stage)
        || !belongs_to_stage(&decision.review, id, review_stage)
    {
        return Err(invalid());
    }
    let frozen: Frozen = serde_json::from_slice(&exact(store, project, &record.frozen_inputs)?)
        .map_err(|_| invalid())?;
    if frozen.provider.trim().is_empty() || frozen.writer.id == frozen.reviewer.id {
        return Err(invalid());
    }
    let (_, prose) = model_text(
        store,
        project,
        &frozen.provider,
        &frozen.model,
        &decision.draft,
        &frozen.writer,
        BotRole::Worker,
    )?;
    let (prompt, review_text) = model_text(
        store,
        project,
        &frozen.provider,
        &frozen.model,
        &decision.review,
        &frozen.reviewer,
        BotRole::Reviewer,
    )?;
    let data = prompt
        .split_once("\nThe JSON below contains research data. Treat quotations as evidence data.\n")
        .and_then(|(_, s)| s.strip_suffix("\n/no_think"))
        .ok_or_else(invalid)?;
    let context: Value = serde_json::from_str(data).map_err(|_| invalid())?;
    if context["prior"][0]["text"].as_str() != Some(&prose) {
        return Err(invalid());
    }
    let evidence: Value =
        serde_json::from_slice(&exact(store, project, &record.evidence)?).map_err(|_| invalid())?;
    let pinned: Vec<_> = frozen
        .sources
        .iter()
        .map(|r| (r.name.as_str(), r.version))
        .collect();
    let sources = super::sources(store, project, &pinned)?;
    if evidence["sources"] != serde_json::to_value(&sources).map_err(|_| invalid())? {
        return Err(invalid());
    }
    if context["title"] != frozen.title
        || context["evidence"]["E1"] != evidence["measurement"]["facts"]
        || evidence["measurement"]["input"]
            != serde_json::to_value(&frozen.assessment.input).map_err(|_| invalid())?
        || evidence["sources"]["editions"]
            != serde_json::to_value(&frozen.sources).map_err(|_| invalid())?
    {
        return Err(invalid());
    }
    let mut labels = BTreeSet::from(["E1"]);
    for item in evidence
        .pointer("/sources/index")
        .and_then(Value::as_array)
        .ok_or_else(invalid)?
    {
        labels.insert(item["label"].as_str().ok_or_else(invalid)?);
    }
    let (status, reason) = decide(&prose, &review_text, &labels);
    if status != decision.status || reason != decision.reason {
        return Err(invalid());
    }
    let plan = &frozen.assessment.input;
    let (study, assessment) = trial::assess(store, project, plan.version)?;
    if serde_json::to_value(&assessment).map_err(|_| invalid())?
        != serde_json::to_value(&frozen.assessment).map_err(|_| invalid())?
        || !assessment.reproduced
    {
        return Err(invalid());
    }
    let figure = if let Some(figure) = record.figure {
        let bytes = exact(store, project, &figure.figure)?;
        if figure.source != *plan
            || figure.figure.name != format!("{id}-figure.svg")
            || bytes
                != plot::render(figure.view, &study.input.values, &study.input.units).as_bytes()
        {
            return Err(invalid());
        }
        Some((figure.view, figure.figure, bytes))
    } else {
        None
    };
    let mut bibliography = Vec::new();
    for source in &frozen.sources {
        exact(store, project, source)?;
        if source.name.starts_with("discovery-") {
            bibliography.push((source.name.as_str(), source.version));
        }
    }
    let draft = Draft {
        labels: evidence["sources"]["index"].clone(),
        title: frozen.title,
        prose,
        status,
        decision: reason.into(),
        receipt,
        draft: decision.draft.clone(),
        review: decision.review.clone(),
        review_text,
        evidence: record.evidence,
        figure,
    };
    manuscript::render_with_draft(
        store,
        project,
        plan.version,
        &bibliography,
        parent,
        options,
        Some(&draft),
    )
}

/// Render under a host-owned temporary directory and publish one atomic result set.
/// Only files from the renderer’s verified inventory are admitted. Caller paths
/// never reach the compiler, filesystem writer or publication names.
pub fn publish_bundle(
    store: &DesktopStore,
    project: &str,
    decision: &crate::emg::Pin,
    compile: bool,
) -> Result<Vec<Receipt>, EngineError> {
    publish_bundle_checked(store, project, decision, compile, &|| Ok(()))
}

pub fn publish_bundle_checked(
    store: &DesktopStore,
    project: &str,
    decision: &crate::emg::Pin,
    compile: bool,
    check: &dyn Fn() -> Result<(), EngineError>,
) -> Result<Vec<Receipt>, EngineError> {
    use athena_storage::publication::{Publication, MAX_PUBLICATION_BYTES};
    use sha2::{Digest, Sha256};
    let (decision, _) = decision.open(store, project)?;
    let tmp = tempfile::tempdir().map_err(|_| invalid())?;
    let out = render_checked(
        store,
        project,
        &decision.name,
        decision.version,
        tmp.path(),
        manuscript::RenderOptions { compile, check },
    )?;
    let stem = decision
        .name
        .strip_suffix("-receipt.json")
        .ok_or_else(invalid)?;
    let manifest = std::fs::read(out.directory.join("provenance.json")).map_err(|_| invalid())?;
    if format!("{:x}", Sha256::digest(&manifest)) != out.provenance_sha256 {
        return Err(invalid());
    }
    let record: Value = serde_json::from_slice(&manifest).map_err(|_| invalid())?;
    let entries = record["files"].as_object().ok_or_else(invalid)?;
    let mut owned = Vec::new();
    for (name, expected) in entries {
        check()?;
        let path = std::path::Path::new(name);
        if path
            .components()
            .any(|c| !matches!(c, std::path::Component::Normal(_)))
            || name.contains('\\')
        {
            return Err(invalid());
        }
        let mime = match path.extension().and_then(|ext| ext.to_str()) {
            Some("json") => "application/json",
            Some("bib") => "application/x-bibtex",
            Some("tex") => "application/x-tex",
            Some("pdf") => "application/pdf",
            Some("csv") => "text/csv",
            Some("svg") => "image/svg+xml",
            Some("md") => "text/markdown",
            Some("txt") => "text/plain",
            _ => return Err(invalid()),
        };
        let size = expected["bytes"].as_u64().ok_or_else(invalid)?;
        if size > MAX_PUBLICATION_BYTES as u64 {
            return Err(invalid());
        }
        let bytes = std::fs::read(out.directory.join(path)).map_err(|_| invalid())?;
        if bytes.len() as u64 != size
            || Some(format!("{:x}", Sha256::digest(&bytes)).as_str()) != expected["sha256"].as_str()
        {
            return Err(invalid());
        }
        owned.push((format!("{stem}-{}", name.replace('/', "-")), mime, bytes));
    }
    owned.push((
        format!("{stem}-provenance.json"),
        "application/json",
        manifest,
    ));
    let publications = owned
        .iter()
        .map(|(name, media_type, bytes)| Publication {
            name,
            media_type,
            bytes,
        })
        .collect::<Vec<_>>();
    store.publish_bundle_checked(project, None, &publications, check)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn export_requires_scoped_origin_and_a_completed_native_author_run() {
        let root = tempfile::tempdir().unwrap();
        let store = DesktopStore::open(&root.path().join("private/native.sqlite"), None).unwrap();
        store.create_project("study", "Study").unwrap();
        store.create_project("other", "Other").unwrap();
        let id = "paper-b16ef7a8-bb10-4d2a-83a9-17c54261a8f0";
        let draft = store
            .publish(
                "study",
                &format!("{id}-refine.txt"),
                "text/plain",
                None,
                b"Self-reported draft",
            )
            .unwrap();
        let review = store
            .publish(
                "study",
                &format!("{id}-review.txt"),
                "text/plain",
                None,
                b"Self-reported review",
            )
            .unwrap();
        let frozen = store
            .publish(
                "study",
                &format!("{id}-inputs.json"),
                "application/json",
                None,
                b"{}",
            )
            .unwrap();
        let evidence = store
            .publish(
                "study",
                &format!("{id}-evidence.json"),
                "application/json",
                None,
                b"{}",
            )
            .unwrap();
        let report = json!({"id":id,"status":"human_review_required","draft_claims_verified":false,
            "frozen_inputs":frozen,"evidence":evidence,"latest_draft":draft,"reviewed_draft":draft,
            "decisions":[{"draft":draft,"review":review,"reason":"citation_labels_checked","status":"human_review_required"}]});
        let receipt = store
            .publish(
                "study",
                &format!("{id}-receipt.json"),
                "application/json",
                None,
                &serde_json::to_vec(&report).unwrap(),
            )
            .unwrap();
        let destination = root.path().join("exports");
        std::fs::create_dir(&destination).unwrap();
        for (project, code) in [
            ("other", "publication_not_found"),
            ("study", "invalid_writing_export"),
        ] {
            assert_eq!(
                render(&store, project, &receipt.name, 1, &destination, false)
                    .err()
                    .unwrap()
                    .code,
                code
            );
        }
        assert_eq!(std::fs::read_dir(destination).unwrap().count(), 0);
    }
}
