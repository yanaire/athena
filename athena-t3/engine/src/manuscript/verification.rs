//! Only the host can assert replay and publish numeric experiment claims.
//! Keep model-written interpretation separate from machine-rendered tables.
use super::*;
use athena_research::autonomous::study::experiment::Metrics;
use regex::Regex;
use std::sync::LazyLock;

fn agrees(counts: &Metrics, accuracy: f64) -> bool {
    let mut sum = 0.;
    for i in 0..2 {
        let n = counts.class_count[i];
        let correct = counts.class_correct[i];
        if n == 0 || correct > n {
            return false;
        }
        let recall = f64::from(correct) / f64::from(n);
        if (recall - counts.class_recall[i]).abs() > f64::EPSILON {
            return false;
        }
        sum += recall;
    }
    (accuracy - counts.balanced_accuracy).abs() <= f64::EPSILON
        && (accuracy - sum / 2.).abs() <= f64::EPSILON
}

pub(crate) fn consistent(v: &Verification) -> bool {
    (0.01..=0.5).contains(&v.minimum_improvement)
        && agrees(&v.baseline_recount, v.baseline_balanced_accuracy)
        && agrees(&v.proposed_recount, v.proposed_balanced_accuracy)
        && v.baseline_recount.class_count == v.proposed_recount.class_count
        && ((v.proposed_balanced_accuracy - v.baseline_balanced_accuracy) - v.improvement).abs()
            <= f64::EPSILON
        && v.supported == (v.reproduced && v.improvement + f64::EPSILON >= v.minimum_improvement)
}

fn revision(reason: impl Into<String>) -> EngineError {
    EngineError::new("revision_required", reason)
}

// The host supplies the numerical results. Leave literature years and names
// such as CO2, 3D and ResNet50 alone. Strip validated citation IDs first.
static CITATION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[e-[a-zA-Z0-9_-]+\]").unwrap());
static QUANTITY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)[+−-]?(?:\d+(?:[.,]\d+)?|[.,]\d+)(?:e[+-]?\d+)?(?:\s*(?:[%％]\s*[pP]?|퍼센트(?:\s*포인트)?|percentage\s*points?|percent\b|pp\b|[kmgµμn]?(?:hz|mm[²³]?|ohms?|Ω|volts?|[vfs]\b)))?").unwrap()
});

fn unbound(text: &str, cited: &[&EvidenceRecord]) -> Option<String> {
    let prose = CITATION.replace_all(text, " ");
    for m in QUANTITY.find_iter(&prose) {
        let token = m.as_str();
        let before = &prose[..m.start()];
        let after = &prose[m.end()..];
        let digits = token.bytes().all(|b| b.is_ascii_digit());
        if digits
            && (before.ends_with(|c: char| c.is_ascii_alphabetic())
                || after.starts_with('D') && matches!(token, "2" | "3")
                || token.len() == 4
                    && cited
                        .iter()
                        .any(|p| p.year.is_some_and(|y| y.to_string() == token)))
        {
            continue;
        }
        // A bibliographic claim may reproduce a value from a cited passage.
        if cited.iter().any(|p| {
            text.contains(&format!("[{}]", p.id))
                && p.excerpt
                    .as_deref()
                    .is_some_and(|e| QUANTITY.find_iter(e).any(|v| v.as_str() == token))
        }) {
            continue;
        }
        return Some(token.to_owned());
    }
    None
}

impl Results {
    /// A model can select an existing trial, never supply or relabel its value.
    /// Remove the bound fields for checks. Fill them only after all checks pass.
    pub(super) fn expand(&self, text: &str, render: bool) -> String {
        let mut section = text.to_owned();
        for (marker, value) in &self.inline_results {
            section = section.replace(marker, if render { value } else { " " });
        }
        section
    }

    pub(super) fn check_evidence(
        &self,
        draft: &Draft,
        cited: &[&EvidenceRecord],
        artifacts: &[Receipt],
    ) -> Result<()> {
        for (trial, v) in &self.trials {
            if self
                .parameters
                .get(trial)
                .and_then(|p| p["minimum_improvement"].as_f64())
                != Some(v.minimum_improvement)
            {
                return Err(invalid(
                    "The verification does not match the registered protocol.",
                ));
            }
            if !v.reproduced {
                return Err(revision(format!("{trial}의 독립 재현이 일치하지 않습니다. 결과를 확인하고 검증을 다시 진행하세요.")));
            }
        }
        if !self.seeds.is_empty() && self.trials.is_empty() {
            return Err(revision("실험 계획만 저장됐고 검증된 측정값이 없습니다. 실행 환경을 확인하고 실험을 마쳐 주세요."));
        }
        if self.summaries.is_empty() && !cited.iter().any(|p| p.excerpt.is_some()) {
            return Err(revision("측정 결과나 인용한 문헌의 본문·초록이 필요합니다. 계획서와 서지 정보만으로는 완료할 수 없습니다."));
        }
        for r in artifacts
            .iter()
            .filter(|r| r.name == "AthenaModel-verification.json")
        {
            let key = format!("freecad.v{}", r.version);
            if !artifacts.iter().any(|a| {
                a.name == "AthenaModel.step" && self.parameters[&key]["stepSha256"] == a.sha256
            }) {
                return Err(invalid("Missing the verified STEP edition."));
            }
        }
        for (section, text) in std::iter::once(("제목", draft.title.as_str()))
            .chain(draft.sections().map(|((_, ko), s)| (ko, s)))
        {
            // Measurements never use a literature excerpt as their authority.
            let papers = if section == "관련 연구" || self.summaries.is_empty() {
                cited
            } else {
                &[]
            };
            let prose = if section == "제목" {
                text.to_owned()
            } else {
                self.expand(text, false)
            };
            if prose.contains("{{") || prose.contains("}}") {
                return Err(revision(format!("{section}에서 연결되지 않은 측정값을 찾았습니다. 실행 기록에서 제공한 표시만 본문에 사용하세요.")));
            }
            if let Some(number) = unbound(&prose, papers) {
                let actual = self
                    .summaries
                    .first()
                    .map(|s| s.as_str())
                    .unwrap_or("인용한 자료에서 확인할 수 없습니다.");
                let fragment = prose
                    .lines()
                    .find(|s| s.contains(&number))
                    .unwrap_or(&prose);
                return Err(revision(format!("{section}의 ‘{}’ 수치에 근거가 연결되지 않았습니다. 수치를 빼거나 검증된 실행 기록을 연결하세요.\n원문 · {}\n근거 · {}",line(&number,64),line(fragment,200),line(actual,480))));
            }
        }
        Ok(())
    }

    pub(super) fn record_engineering(
        &mut self,
        r: &Receipt,
        data: &[u8],
        lang: Language,
    ) -> Result<()> {
        let invalid_result = || invalid("Missing verified engineering result.");
        let report: Value = serde_json::from_slice(data).map_err(|_| invalid_result())?;
        match r.name.as_str() {
            "rc_simulation.json" => {
                let rc: athena_tooling::engineering_rc::RcFilterSimulation =
                    serde_json::from_value(report).map_err(|_| invalid_result())?;
                rc.input.validate()?;
                if rc.ac_samples.is_empty() || rc.transient_samples.is_empty() {
                    return Err(invalid_result());
                }
                for (field, value) in [
                    ("cutoff_hz", rc.measured_cutoff_hz),
                    ("tau_s", rc.measured_tau_s),
                    ("rise_time_s", rc.measured_rise_time_s),
                ] {
                    if value <= 0. {
                        return Err(invalid_result());
                    }
                    self.metrics
                        .insert(format!("ngspice.v{}.{field}", r.version), value);
                }
                self.summaries.push(format!(
                    "ngspice · {} {} Hz · {} {} s",
                    lang.label("Cutoff", "차단 주파수"),
                    rc.measured_cutoff_hz,
                    lang.label("Time constant", "시정수"),
                    rc.measured_tau_s
                ));
            }
            "AthenaModel-verification.json" => {
                let step = &report["verification"]["files"]["AthenaModel.step"];
                if step["valid"] != true || report["operation"] != "author_and_reopen" {
                    return Err(invalid_result());
                }
                let key = format!("freecad.v{}", r.version);
                let sizes = step["dimensionsMm"]
                    .as_array()
                    .filter(|a| a.len() == 3)
                    .ok_or_else(invalid_result)?;
                for (i, x) in sizes.iter().enumerate() {
                    self.metrics.insert(
                        format!("{key}.dimension{i}"),
                        x.as_f64().filter(|v| *v > 0.).ok_or_else(invalid_result)?,
                    );
                }
                self.summaries.push(format!(
                    "FreeCAD · STEP · {} × {} × {} mm",
                    sizes[0], sizes[1], sizes[2]
                ));
                self.parameters
                    .insert(key, json!({"stepSha256":report["stepSha256"]}));
            }
            "plugin_execution.json" => {
                let label = report["tool"].as_str().ok_or_else(invalid_result)?;
                if !report["checks"].as_array().is_some_and(|a| !a.is_empty())
                    || !report["files"].as_array().is_some_and(|a| !a.is_empty())
                {
                    return Err(invalid_result());
                }
                self.summaries.push(format!(
                    "{} · {}",
                    markdown(label),
                    lang.label("Plugin checks recorded", "플러그인 검증 기록 저장")
                ));
                self.parameters
                    .insert(format!("plugin.v{}", r.version), report);
            }
            _ => return Err(invalid_result()),
        }
        Ok(())
    }
}

/// Failed scientific checks retain a visibly marked draft, never a sealed archive.
pub(crate) fn save_draft(
    store: &DesktopStore,
    project: &str,
    input: Value,
    reason: &str,
    previous: Option<&Receipt>,
) -> Result<Receipt> {
    let draft: Draft = serde_json::from_value(input).map_err(|_| invalid("Invalid draft"))?;
    let mut text = format!(
        "# 검토가 필요한 초안 · {}\n\n> {}\n",
        markdown(&draft.title),
        markdown(&line(reason, 1000))
    );
    for ((_, ko), section) in draft.sections() {
        let _ = writeln!(text, "\n## {ko}\n\n{}", section.trim());
    }
    if let Some(r) = previous.filter(|r| r.name == DRAFT) {
        let (edition, bytes) = store.publication(project, DRAFT, r.version)?;
        if &edition == r && bytes == text.as_bytes() {
            return Ok(edition);
        }
    }
    store.publish(project, DRAFT, "text/markdown", None, text.as_bytes())
}
