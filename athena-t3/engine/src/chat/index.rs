//! Renderer metadata is derived from stored receipts. An imported JSON file
//! can never grant itself replay status by declaring a successful trial.
use super::*;
use crate::host::{Artifact, OutputIndex, Study, Trial};
use athena_research::autonomous::study::experiment::Verification;

fn trial(
    store: &DesktopStore,
    state: &Checkpoint,
    position: usize,
    data: &[u8],
) -> Result<Option<Trial>> {
    let r = &state.outputs[position];
    let Some(id) = r.name.strip_suffix("-verification_report.json") else {
        return Ok(None);
    };
    let v: Verification =
        serde_json::from_slice(data).map_err(|_| invalid("Invalid trial verification."))?;
    let protocol_name = format!("{id}-protocol.json");
    let pin = state.outputs[..position]
        .iter()
        .rev()
        .find(|p| p.name == protocol_name)
        .ok_or_else(|| invalid("Missing registered protocol."))?;
    let (edition, raw) = store.publication(PROJECT, &pin.name, pin.version)?;
    let protocol: Protocol =
        serde_json::from_slice(&raw).map_err(|_| invalid("Invalid registered protocol."))?;
    protocol.validate()?;
    if edition != *pin
        || !manuscript::consistent(&v)
        || protocol.minimum_improvement != v.minimum_improvement
    {
        return Err(invalid("Trial does not match the stored verification."));
    }
    Ok(Some(Trial {
        receipt: r.clone(),
        baseline: v.baseline_balanced_accuracy,
        proposed: v.proposed_balanced_accuracy,
        minimum: v.minimum_improvement,
        improvement: v.improvement,
        reproduced: v.reproduced,
        supported: v.supported,
        seed: protocol.seed,
    }))
}

pub(crate) fn index(dir: &Path, thread: &str) -> Result<OutputIndex> {
    let path = path(dir, thread);
    if !path.exists() {
        return Ok(OutputIndex::default());
    }
    let store = DesktopStore::open_existing(&path)?;
    let (state, _) = Checkpoint::load(&store)?;
    let mut trials = Vec::new();
    let mut findings = Vec::new();
    let papers = state.discovery(&store)?;
    let records = papers.as_ref().map_or(&[][..], |d| d.records.as_slice());
    for (i, r) in state.outputs.iter().enumerate().skip(state.first) {
        if r.name.ends_with("-verification_report.json") {
            let (pin, raw) = store.publication(PROJECT, &r.name, r.version)?;
            if pin != *r {
                return Err(invalid("Output digest mismatch."));
            }
            if let Some(proof) = trial(&store, &state, i, &raw)? {
                trials.push(proof)
            }
        } else if let Some(measurement) = manuscript::finding(&store, PROJECT, r)? {
            findings.push(measurement);
        }
    }
    let study = (!state.status.is_empty()).then(|| Study {
        status: state.visible_status().to_owned(),
        goal: state
            .steps
            .first()
            .is_some_and(|s| s == "begin")
            .then(|| state.goal.clone()),
        remaining_steps: state.remaining_steps(),
        sources: records.len(),
        with_excerpts: records.iter().filter(|p| p.excerpt.is_some()).count(),
        reviewed: state.review.is_some(),
        findings,
        pending: state.pending.clone(),
        last_step: state.steps.last().cloned(),
        revision: state.revision.clone(),
        last_error: state.last_error.clone(),
        remaining_seconds: state.remaining(),
        searches: state.searches,
        experiments: state.experiments,
        first_output: state.first,
        trials,
    });
    Ok(OutputIndex {
        outputs: state.outputs,
        study,
        ..OutputIndex::default()
    })
}

pub(crate) fn artifact(dir: &Path, thread: &str, name: &str, version: u64) -> Result<Artifact> {
    let store = DesktopStore::open_existing(&path(dir, thread))?;
    let (state, _) = Checkpoint::load(&store)?;
    let (i, pin) = state
        .outputs
        .iter()
        .enumerate()
        .find(|(_, r)| r.name == name && r.version == version)
        .ok_or_else(|| invalid("No such output in this thread."))?;
    let (receipt, bytes) = store.publication(PROJECT, name, version)?;
    if &receipt != pin {
        return Err(invalid("Output digest mismatch."));
    }
    let trial = trial(&store, &state, i, &bytes)?;
    Ok(Artifact {
        receipt,
        bytes,
        trial,
    })
}

pub(crate) fn outputs(dir: &Path, thread: &str, item: Option<(&str, u64)>) -> Result<Value> {
    if let Some((name, version)) = item {
        let file = artifact(dir, thread, name, version)?;
        return Ok(json!({"data":STANDARD.encode(file.bytes),"trial":file.trial}));
    }
    Ok(json!(index(dir, thread)?))
}
