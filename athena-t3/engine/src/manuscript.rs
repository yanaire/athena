//! Assemble a paper from a draft, the immutable study receipts and the retrieved
//! evidence. The draft supplies interpretation. The host owns links and data.
use super::literature::{line, markdown};
use athena_core::{v040::ArtifactRef, EngineError};
use athena_research::autonomous::study::{
    cancelled,
    experiment::{Protocol, Verification},
    literature::{Coverage, Discovery, EvidenceRecord},
};
use athena_runtime::CancellationToken;
use athena_storage::{
    publication::{Publication, Receipt, MAX_PUBLICATION_BYTES},
    DesktopStore,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
};

mod bundle;
mod verification;
pub(crate) use verification::{consistent, save_draft};
type Result<T> = std::result::Result<T, EngineError>;
const REPORT: &str = "manuscript.md";
pub(super) const DRAFT: &str = "manuscript-draft.md";
const ARCHIVE: &str = "project.athena";

fn invalid(message: &str) -> EngineError {
    EngineError::new("invalid_manuscript", message)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Draft {
    title: String,
    #[serde(rename = "abstract")]
    abstract_text: String,
    introduction: String,
    related_work: String,
    methods: String,
    results_analysis: String,
    discussion: String,
    limitations: String,
    conclusion: String,
}

type Heading = (&'static str, &'static str);

impl Draft {
    fn sections(&self) -> [(Heading, &str); 8] {
        [
            (("Abstract", "초록"), &self.abstract_text),
            (("Introduction", "서론"), &self.introduction),
            (("Related work", "관련 연구"), &self.related_work),
            (("Methods", "연구 방법"), &self.methods),
            (("Analysis", "결과 해석"), &self.results_analysis),
            (("Discussion", "논의"), &self.discussion),
            (("Limitations", "한계"), &self.limitations),
            (("Conclusion", "결론"), &self.conclusion),
        ]
    }

    fn validate<'a>(&self, papers: &'a [EvidenceRecord]) -> Result<Vec<&'a EvidenceRecord>> {
        if self.title.trim().is_empty()
            || self.title.len() > 1024
            || self.title.contains(['\n', '\r'])
        {
            return Err(invalid("Provide a single-line paper title."));
        }
        let mut cited = Vec::new();
        let mut seen = BTreeSet::new();
        for (index, text) in std::iter::once(self.title.as_str())
            .chain(self.sections().map(|(_, s)| s))
            .enumerate()
        {
            if text.len() > 32 * 1024
                || text
                    .chars()
                    .any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r'))
                || text
                    .lines()
                    .any(|s| s.trim_start().starts_with(['#', '`', '<']))
            {
                return Err(invalid("Use plain text sections of at most 32 KiB each."));
            }
            let mut prose = String::new();
            let mut rest = text;
            while let Some((before, tail)) = rest.split_once('[') {
                let (id, after) = tail.split_once(']').ok_or_else(citation_error)?;
                let paper = papers
                    .iter()
                    .find(|p| p.id == id)
                    .ok_or_else(citation_error)?;
                if before.ends_with('!') || after.trim_start().starts_with(['(', ':']) {
                    return Err(citation_error());
                }
                if seen.insert(id) {
                    cited.push(paper);
                }
                prose.push_str(before);
                prose.push(' ');
                rest = after;
            }
            prose.push_str(rest);
            if prose.contains(']') || external_reference(&prose) {
                return Err(citation_error());
            }
            if index != 0 && prose.trim().len() < 40 {
                return Err(invalid(
                    "Write at least 40 bytes of prose per section, excluding citations.",
                ));
            }
        }
        if !papers.is_empty() && !self.related_work.contains("[e-") {
            return Err(invalid("Cite retrieved [e-...] records in related_work."));
        }
        Ok(cited)
    }
}

fn citation_error() -> EngineError {
    invalid(
        "Use only exact [e-...] citations from this study. The host supplies the DOI and links.",
    )
}

// Citation IDs have already been removed. Forbid bare identifiers as well as
// links in the remaining text, including bare DOI and protocol-relative URLs.
fn external_reference(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    [
        "//",
        "http:",
        "https:",
        "www.",
        "doi:",
        "doi.org",
        "mailto:",
        "file:",
        "data:text/",
        "javascript:",
    ]
    .iter()
    .any(|s| lower.contains(s))
        || lower.match_indices("10.").any(|(i, _)| {
            let rest = &lower[i + 3..];
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            digits >= 4 && rest[digits..].starts_with('/')
        })
        || lower.match_indices("e-").any(|(i, _)| {
            !lower[..i].ends_with(|c: char| c.is_ascii_alphanumeric())
                && lower[i + 2..].starts_with(|c: char| c.is_ascii_alphanumeric())
        })
}

#[derive(Clone, Copy)]
struct Language(bool);

impl Language {
    fn label(self, en: &'static str, ko: &'static str) -> &'static str {
        if self.0 {
            ko
        } else {
            en
        }
    }
    fn yes(self, value: bool) -> &'static str {
        if value {
            self.label("yes", "예")
        } else {
            self.label("no", "아니요")
        }
    }
}

fn references(md: &mut String, lang: Language, cited: &[&EvidenceRecord]) {
    let _ = writeln!(md, "\n## {}\n", lang.label("References", "참고 문헌"));
    if cited.is_empty() {
        md.push_str(lang.label(
            "No external literature was cited.\n",
            "인용한 외부 문헌이 없습니다.\n",
        ));
    }
    for paper in cited {
        let coverage = match paper.coverage {
            Coverage::OpenFullText => lang.label("Open full-text excerpt", "공개 원문 발췌"),
            Coverage::Abstract => lang.label("Abstract excerpt", "초록 발췌"),
            Coverage::MetadataOnly => lang.label("Metadata only", "서지 정보만 확인"),
        };
        let mut parts = vec![format!(
            "[{}] {}",
            paper.id,
            markdown(&line(&paper.title, 1024))
        )];
        if !paper.authors.is_empty() {
            let mut names = paper
                .authors
                .iter()
                .take(6)
                .map(|a| markdown(&line(a, 96)))
                .collect::<Vec<_>>()
                .join(", ");
            if paper.authors.len() > 6 {
                names.push_str(lang.label(" et al.", " 외"));
            }
            parts.push(names);
        }
        if let Some(year) = paper.year {
            parts.push(year.to_string());
        }
        parts.push(coverage.into());
        if let Some(url) = &paper.url {
            parts.push(format!("<{url}>"));
        }
        let _ = writeln!(md, "{}\n", parts.join(" · "));
    }
}

#[derive(Default)]
struct Results {
    seeds: BTreeMap<String, u64>,
    trials: BTreeMap<String, Verification>,
    parameters: BTreeMap<String, Value>,
    metrics: BTreeMap<String, f64>,
    summaries: Vec<String>,
    inline_results: BTreeMap<String, String>,
    datasets: Vec<(ArtifactRef, Receipt)>,
}

impl Results {
    fn record(&mut self, receipt: &Receipt, data: &[u8], lang: Language) -> Result<()> {
        let name = &receipt.name;
        if name == "observations-analysis.json" {
            let report: Value =
                serde_json::from_slice(data).map_err(|_| invalid("Invalid CSV analysis."))?;
            let rows = report["result"]["statistics"]
                .as_array()
                .ok_or_else(|| invalid("Missing CSV statistics."))?;
            let key = format!("table.v{}", receipt.version);
            self.parameters.insert(
                key.clone(),
                json!({"sha256":report["source"]["sha256"],"selection":report["selection"]}),
            );
            for (i, row) in rows.iter().enumerate() {
                let column = markdown(&line(row["column"].as_str().unwrap_or_default(), 128));
                let mut label = vec![format!("CSV v{} · {column}", receipt.version)];
                for (field, en, ko) in [
                    ("count", "Count", "수치 개수"),
                    ("mean", "Mean", "평균"),
                    ("min", "Minimum", "최솟값"),
                    ("max", "Maximum", "최댓값"),
                    ("missing", "Missing", "결측"),
                    ("nonNumeric", "Non-numeric", "비수치"),
                ] {
                    if let Some(n) = row[field].as_f64() {
                        self.metrics.insert(format!("{key}.col{i}.{field}"), n);
                        label.push(format!("{} {n}", lang.label(en, ko)));
                    }
                }
                self.summaries.push(label.join(" · "));
            }
            return Ok(());
        }
        if name == crate::signal::MEASUREMENTS {
            return self.record_signal(receipt, data, lang);
        }
        if name == "rc_measurements.json" {
            return self.record_rc(receipt, data, lang);
        }
        if matches!(
            name.as_str(),
            "AthenaModel-verification.json" | "rc_simulation.json" | "plugin_execution.json"
        ) {
            return self.record_engineering(receipt, data, lang);
        }
        if let Some(trial) = name.strip_suffix("-protocol.json") {
            let protocol: Protocol =
                serde_json::from_slice(data).map_err(|_| invalid("Unreadable protocol."))?;
            protocol.validate()?;
            if self
                .seeds
                .insert(trial.into(), protocol.seed.into())
                .is_some()
            {
                return Err(invalid("Duplicate trial protocol."));
            }
            self.parameters.insert(trial.into(), json!(protocol));
        }
        if let Some(trial) = name.strip_suffix("-verification_report.json") {
            let v: Verification = serde_json::from_slice(data)
                .map_err(|_| invalid("Unreadable verification report."))?;
            let baseline = v.baseline_balanced_accuracy;
            let proposed = v.proposed_balanced_accuracy;
            if !verification::consistent(&v) {
                return Err(invalid("Inconsistent trial verification."));
            }
            if v.reproduced {
                for (key, value) in [
                    ("baseline_balanced_accuracy", baseline),
                    ("proposed_balanced_accuracy", proposed),
                    ("improvement", v.improvement),
                ] {
                    self.metrics.insert(format!("{trial}.{key}"), value);
                }
            }
            let mut summary = format!(
                "{} · {} · {} {:.2}% → {:.2}% · Δ {:+.2} pp · {} {:.2} pp · {} {} · {} {}",
                trial,
                lang.label("Synthetic data", "합성 데이터"),
                lang.label("Balanced accuracy", "균형 정확도"),
                baseline * 100.,
                proposed * 100.,
                v.improvement * 100.,
                lang.label("Threshold", "기준 개선폭"),
                v.minimum_improvement * 100.,
                lang.label("Reproduced", "독립 재현"),
                lang.yes(v.reproduced),
                lang.label("Hypothesis supported", "가설 지지"),
                lang.yes(v.supported)
            );
            let _ = write!(
                summary,
                " · Python {}",
                markdown(&line(&v.replay_python_version, 48))
            );
            self.inline_results.insert(
                format!("{{{{{trial}.result}}}}"),
                format!(
                    "{trial} · {} · {} {:.2}% → {:.2}% ({:+.2} {})",
                    lang.label("synthetic data", "합성 데이터"),
                    lang.label("balanced accuracy", "균형 정확도"),
                    baseline * 100.,
                    proposed * 100.,
                    v.improvement * 100.,
                    lang.label("pp", "%p")
                ),
            );
            self.summaries.push(summary);
            if self.trials.insert(trial.into(), v).is_some() {
                return Err(invalid("Duplicate trial verification."));
            }
        }
        if name.ends_with("box_measurements.json") {
            let measurements: Value = serde_json::from_slice(data)
                .map_err(|_| invalid("Unreadable box measurements."))?;
            let mut dimensions = Vec::new();
            for (field, unit) in [
                ("lengthMm", "mm"),
                ("widthMm", "mm"),
                ("heightMm", "mm"),
                ("volumeMm3", "mm³"),
                ("surfaceAreaMm2", "mm²"),
            ] {
                let number = measurements[field]
                    .as_f64()
                    .filter(|n| *n > 0. && measurements["verified"] == true)
                    .ok_or_else(|| invalid("Missing verified box measurements."))?;
                self.metrics
                    .insert(format!("box.v{}.{field}", receipt.version), number);
                dimensions.push(format!("{number} {unit}"));
            }
            self.summaries.push(format!(
                "CAD v{} · {} · {} {} · {} {}",
                receipt.version,
                dimensions[..3].join(" × "),
                lang.label("Volume", "부피"),
                dimensions[3],
                lang.label("Surface area", "겉넓이"),
                dimensions[4]
            ));
        }
        Ok(())
    }

    fn record_signal(&mut self, receipt: &Receipt, data: &[u8], lang: Language) -> Result<()> {
        let analysis: crate::signal::Analysis =
            serde_json::from_slice(data).map_err(|_| invalid("Unreadable signal measurements."))?;
        let signal = analysis.signal;
        let key = format!("signal.v{}", receipt.version);
        self.summaries.push(format!(
            "CSV v{} · {} Hz · {} {} · {}",
            analysis.source.version,
            signal.sampling_hz,
            signal.frame_range[1],
            lang.label("samples per channel", "개 표본씩"),
            lang.label(
                "Descriptive RMS only. Uniform sampling is assumed. No class labels were supplied.",
                "균일한 표본 간격을 가정한 RMS 요약입니다. 분류용 정답은 제공되지 않았습니다."
            )
        ));
        for row in &signal.rows {
            let (Some(early), Some(late)) = (row.early_rms, row.late_rms) else {
                return Err(invalid("Incomplete RMS windows."));
            };
            self.summaries.push(format!(
                "{} · RMS {} {} · {} {} {} · {} {} {}",
                markdown(&row.channel),
                row.rms,
                markdown(&row.unit),
                lang.label("Early", "전반"),
                early,
                markdown(&row.unit),
                lang.label("Late", "후반"),
                late,
                markdown(&row.unit),
            ));
            for (field, value) in [("rms", row.rms), ("early_rms", early), ("late_rms", late)] {
                self.metrics
                    .insert(format!("{key}.{}.{field}", row.channel), value);
            }
        }
        self.parameters.insert(key, json!({
            "sampling_hz":signal.sampling_hz,"frame_range":signal.frame_range,
            "half_split_frame":signal.half_split_frame, "csv_sha256":analysis.source.sha256,
            "selected_samples_sha256":signal.selected_samples_sha256,
            "channels":signal.rows.iter().map(|r| json!({"name":r.channel,"unit":r.unit})).collect::<Vec<_>>()
        }));
        for dataset in [analysis.source, signal.dataset] {
            self.datasets.push((dataset, receipt.clone()));
        }
        Ok(())
    }

    fn record_rc(&mut self, receipt: &Receipt, data: &[u8], lang: Language) -> Result<()> {
        let error = || invalid("Missing verified RC simulation results.");
        let rc: Value = serde_json::from_slice(data).map_err(|_| error())?;
        let met = rc["toleranceMet"].as_bool().ok_or_else(error)?;
        let key = format!("rc.v{}", receipt.version);
        for field in [
            "targetHz",
            "toleranceHz",
            "resistanceOhm",
            "capacitanceF",
            "cutoffHz",
            "absoluteErrorHz",
        ] {
            let number = rc[field]
                .as_f64()
                .filter(|x| *x >= 0. && rc["verified"] == true)
                .ok_or_else(error)?;
            self.metrics.insert(format!("{key}.{field}"), number);
        }
        self.summaries.push(format!(
            "{} v{} · R {} Ω · C {} F · {} {} ± {} Hz · {} {} Hz · {} {} Hz · {} {}",
            lang.label(
                "Ideal RC low-pass simulation",
                "이상적 RC 저역 통과 필터 시뮬레이션"
            ),
            receipt.version,
            rc["resistanceOhm"],
            rc["capacitanceF"],
            lang.label("Target", "목표"),
            rc["targetHz"],
            rc["toleranceHz"],
            lang.label("Cutoff", "차단 주파수"),
            rc["cutoffHz"],
            lang.label("Absolute error", "절대 오차"),
            rc["absoluteErrorHz"],
            lang.label("Within tolerance", "허용 오차 충족"),
            lang.yes(met)
        ));
        Ok(())
    }

    fn render(&self, md: &mut String, lang: Language) {
        if self.summaries.is_empty() {
            return;
        }
        let _ = writeln!(
            md,
            "\n## {}\n",
            lang.label("Recorded results", "기록된 결과")
        );
        for result in &self.summaries {
            let _ = writeln!(md, "- {result}");
        }
    }
}

/// Use the same pinned measurements for the side panel and the paper. Only
/// a compact excerpt is public here. The complete table remains in the file.
pub(crate) fn finding(
    store: &DesktopStore,
    project: &str,
    receipt: &Receipt,
) -> Result<Option<crate::host::Finding>> {
    let name = receipt.name.as_str();
    if !matches!(
        name,
        "observations-analysis.json"
            | crate::signal::MEASUREMENTS
            | "rc_measurements.json"
            | "AthenaModel-verification.json"
            | "rc_simulation.json"
            | "plugin_execution.json"
    ) && !name.ends_with("box_measurements.json")
    {
        return Ok(None);
    }
    let bytes = verified(store, project, receipt)?;
    let summary = |lang| -> Result<String> {
        let mut results = Results::default();
        results.record(receipt, &bytes, lang)?;
        let take = if name == crate::signal::MEASUREMENTS {
            2
        } else {
            1
        };
        let lines = results
            .summaries
            .iter()
            .take(take)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("\n");
        Ok(line(&lines, 420))
    };
    Ok(Some(crate::host::Finding {
        receipt: receipt.clone(),
        summary: summary(Language(false))?,
        summary_ko: summary(Language(true))?,
    }))
}

fn verified(store: &DesktopStore, project: &str, receipt: &Receipt) -> Result<Vec<u8>> {
    let (saved, data) = store.publication(project, &receipt.name, receipt.version)?;
    if saved != *receipt {
        return Err(invalid("Source receipt does not match the stored edition."));
    }
    Ok(data)
}

pub(crate) fn publish(
    store: &DesktopStore,
    project: &str,
    goal: &str,
    input: Value,
    discovery: Option<&Discovery>,
    artifacts: &[Receipt],
    cancel: &CancellationToken,
) -> Result<Vec<Receipt>> {
    let check = || {
        if cancel.is_cancelled() {
            Err(cancelled())
        } else {
            Ok(())
        }
    };
    check()?;
    let draft: Draft = serde_json::from_value(input)
        .map_err(|_| invalid("Provide the complete paper draft, including all eight sections."))?;
    let cited = draft.validate(discovery.map_or(&[], |d| d.records.as_slice()))?;
    let lang = Language(
        draft
            .introduction
            .chars()
            .any(|c| ('가'..='힣').contains(&c)),
    );
    // Load the exact pinned editions before taking the publication write lock.
    let mut files = BTreeMap::new();
    let mut size = 0usize;
    let mut results = Results::default();
    let mut seen = BTreeMap::new();
    for r in artifacts {
        check()?;
        // Open access allows reading. Do not assume a redistribution licence.
        if matches!(r.name.as_str(), REPORT | ARCHIVE | DRAFT)
            || r.media_type == "application/pdf"
            || r.name.starts_with("article-e-")
        {
            continue;
        }
        if let Some(previous) = seen.insert((&r.name, r.version), r) {
            if previous != r {
                return Err(invalid("Conflicting receipts for the same source edition."));
            }
            continue;
        }
        let data = verified(store, project, r)?;
        size = size.saturating_add(data.len());
        if size > MAX_PUBLICATION_BYTES {
            return Err(invalid(
                "Combined attachments exceed the 8 MiB archive limit.",
            ));
        }
        results.record(r, &data, lang)?;
        let mut path = r.name.clone();
        if files.contains_key(&path) {
            path = format!("v{}/{}", r.version, r.name);
        }
        files.insert(path, (r.clone(), data));
    }
    results.check_evidence(&draft, &cited, artifacts)?;
    // Source pages and full text may be nonredistributable. Verify local pins
    // and carry source hashes into the archive without copying provider payloads.
    let mut sources = BTreeMap::new();
    for paper in &cited {
        if paper.origins.is_empty() {
            return Err(citation_error());
        }
        for r in paper
            .origins
            .iter()
            .flat_map(|o| [&o.page.page, &o.edition])
            .chain(&paper.full_text)
        {
            check()?;
            if let Some(prev) = sources.insert((&r.name, r.version), r) {
                if prev != r {
                    return Err(citation_error());
                }
            } else {
                verified(store, project, r)?;
            }
        }
        results.parameters.insert(paper.id.clone(),json!({
            "coverage":paper.coverage,"doi":paper.doi,"url":paper.url,
            "origins":paper.origins.iter().map(|o|json!({"provider":o.provider,"page":o.page.page.sha256,"index":o.page.index,"edition":o.edition.sha256})).collect::<Vec<_>>(),
            "full_text":paper.full_text.as_ref().map(|r|&r.sha256),
        }));
    }

    let mut md = format!("# {}\n", markdown(draft.title.trim()));
    for ((en, ko), text) in draft.sections() {
        if en == "Analysis" {
            results.render(&mut md, lang);
        }
        let section = results.expand(text.trim(), true);
        let _ = writeln!(md, "\n## {}\n\n{}", lang.label(en, ko), section);
        if en == "Limitations" {
            let _=writeln!(md,"\n{}",lang.label(
                "Interpretations are model-authored. Receipt checks establish file integrity. Literature coverage is limited to the records and excerpts retrieved. Simulations and CAD calculations provide no independent real-world validation.",
                "본문의 해석은 모델이 작성했습니다. 저장 기록은 파일의 무결성을 확인합니다. 문헌 근거는 검색된 서지 정보와 발췌문에 한정됩니다. 시뮬레이션과 CAD 계산은 실물이나 실제 모집단에서의 검증을 대신할 수 없습니다."));
        }
    }
    references(&mut md, lang, &cited);
    if !files.is_empty() {
        let _ = writeln!(md, "\n## {}\n", lang.label("Source editions", "근거 자료"));
        for (r, _) in files.values() {
            let _ = writeln!(
                md,
                "- {} · v{} · SHA-256 {}",
                markdown(&r.name),
                r.version,
                r.sha256
            );
        }
    }

    let edition = Publication {
        name: REPORT,
        media_type: "text/markdown",
        bytes: md.as_bytes(),
    };
    store.publish_sealed_bundle(
        project,
        &[edition],
        ARCHIVE,
        |new| {
            check()?;
            files.insert(REPORT.into(), (new[0].clone(), md.as_bytes().to_vec()));
            bundle::seal(project, goal, results, files, sources.into_values())
        },
        check,
    )
}

#[cfg(test)]
mod tests;
