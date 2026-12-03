//! Verify bibliographic identity against a dated Crossref record.
use crate::discovery::{doi, registered_work, Paper, Search};
use athena_core::EngineError;
use athena_storage::{publication::Receipt, DesktopStore};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    time::{SystemTime, UNIX_EPOCH},
};

fn invalid() -> EngineError {
    EngineError::new(
        "invalid_citation",
        "Select one DOI from the specified discovery edition.",
    )
}

pub(crate) fn canonical_text(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Field agreement is relative to a specific provider record.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub struct FieldAgreement {
    pub title: bool,
    pub year: Option<bool>,
    pub ordered_author_names: Option<bool>,
}

pub fn field_agreement(saved: &Paper, registered: &Paper) -> FieldAgreement {
    let title = canonical_text(&saved.title) == canonical_text(&registered.title);
    let year = saved.year.zip(registered.year).map(|(a, b)| a == b);
    let authors = if saved.authors.is_empty() || registered.authors.is_empty() {
        None
    } else {
        Some(
            saved
                .authors
                .iter()
                .map(|a| canonical_author(a))
                .eq(registered.authors.iter().map(|a| canonical_author(a))),
        )
    };
    FieldAgreement {
        title,
        year,
        ordered_author_names: authors,
    }
}

fn canonical_author(value: &str) -> String {
    if let Some((family, given)) = value.split_once(',') {
        canonical_text(&format!("{given} {family}"))
    } else {
        canonical_text(value)
    }
}

fn comparison(saved: &Paper, registered: &Paper) -> Value {
    let fields = field_agreement(saved, registered);
    let FieldAgreement {
        title,
        year,
        ordered_author_names: authors,
    } = fields;
    let status = if !title || year == Some(false) || authors == Some(false) {
        "metadata_difference"
    } else if year.is_none() || authors.is_none() {
        "partial_metadata_match"
    } else {
        "metadata_match"
    };
    let references: BTreeSet<_> = registered.raw["reference"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| entry["DOI"].as_str().and_then(doi))
        .collect();
    json!({"status":status,"fields":fields,
        "registered_reference_dois":references,"claim_support_assessed":false})
}

pub async fn verify(
    store: &DesktopStore,
    project: &str,
    name: &str,
    version: u64,
    requested: &str,
) -> Result<Receipt, EngineError> {
    let id = doi(requested).ok_or_else(invalid)?;
    let (source, bytes) = store.publication(project, name, version)?;
    if source.media_type != "application/json" || !name.starts_with("discovery-") {
        return Err(invalid());
    }
    let search: Search = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    if name != format!("discovery-{}.json", search.provider) || search.papers.len() > 20 {
        return Err(invalid());
    }
    let mut records = search
        .papers
        .iter()
        .filter(|p| p.doi.as_deref().and_then(doi).as_ref() == Some(&id));
    let saved = records.next().ok_or_else(invalid)?;
    if records.next().is_some() {
        return Err(invalid());
    }
    let registered = registered_work(&id).await?;
    let comparison = match registered.as_ref() {
        Some(paper) => comparison(saved, paper),
        None => json!({"status":"not_found_at_crossref","claim_support_assessed":false}),
    };
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| EngineError::new("invalid_time", "System time is unavailable."))?
        .as_secs();
    let report = json!({"schema_version":1,"source":source,"source_record":saved.id,"doi":id,
        "authority":"Crossref","retrieved_unix":timestamp,"comparison":comparison,
        "authority_record":registered.map(|p| p.raw)});
    let bytes = serde_json::to_vec(&report).map_err(|_| invalid())?;
    store.publish(
        project,
        "citation-verification.json",
        "application/json",
        None,
        &bytes,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paper() -> Paper {
        Paper {
            id: "10.1000/test".into(),
            doi: Some("10.1000/test".into()),
            title: "Public title".into(),
            year: Some(2024),
            authors: vec!["Family, Given".into()],
            oa_url: None,
            raw: json!({"reference":[{"DOI":"https://doi.org/10.1000/CITED"},{"DOI":"10.1000/cited"},{"DOI":"invalid"}]}),
        }
    }
    #[test]
    fn requires_agreement_and_distinguishes_missing_fields() {
        let mut saved = paper();
        let registered = paper();
        saved.title = " public   TITLE ".into();
        let record = comparison(&saved, &registered);
        assert_eq!(record["status"], "metadata_match");
        assert_eq!(
            record["registered_reference_dois"],
            json!(["10.1000/cited"])
        );
        saved.authors.clear();
        assert_eq!(
            comparison(&saved, &registered)["status"],
            "partial_metadata_match"
        );
        saved.year = Some(2023);
        assert_eq!(
            comparison(&saved, &registered)["status"],
            "metadata_difference"
        );
    }
}
