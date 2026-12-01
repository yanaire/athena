//! Condition-aware time-domain EMG measurements from an immutable project CSV.
use crate::trial::{self, PlanInput};
use athena_core::EngineError;
use athena_storage::{
    publication::{Publication, Receipt},
    DesktopStore,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

type Result<T> = std::result::Result<T, EngineError>;
const WINDOW: usize = 32;
const MAX_SAMPLES: usize = WINDOW * 128;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pin {
    pub name: String,
    pub version: u64,
    pub sha256: String,
}

impl From<&Receipt> for Pin {
    fn from(r: &Receipt) -> Self {
        Self {
            name: r.name.clone(),
            version: r.version,
            sha256: r.sha256.clone(),
        }
    }
}

impl Pin {
    pub fn open(&self, store: &DesktopStore, project: &str) -> Result<(Receipt, Vec<u8>)> {
        let (receipt, data) = store.publication(project, &self.name, self.version)?;
        if receipt.sha256 != self.sha256 {
            return Err(EngineError::new(
                "edition_changed",
                "The selected publication digest changed.",
            ));
        }
        Ok((receipt, data))
    }
}

#[derive(Serialize, Deserialize, Debug)]
pub struct Origin {
    pub dataset: Receipt,
    pub analysis: Receipt,
    pub condition: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct Condition {
    samples: usize,
    sampling_hz: f64,
    rms_mv: f64,
    mean_absolute_mv: f64,
    window_rms_mv: Vec<f64>,
    trailing_samples_outside_windows: usize,
}

#[derive(Serialize, Deserialize)]
struct Measurement {
    schema_version: u8,
    input: Receipt,
    synthetic: bool,
    window_samples: usize,
    conditions: BTreeMap<String, Condition>,
}

#[derive(Serialize)]
pub struct Output {
    pub input: Receipt,
    pub metrics: Receipt,
    pub figure: Receipt,
    pub verification: Receipt,
    pub summary: Receipt,
    pub windows: Receipt,
}

fn invalid(reason: &'static str) -> EngineError {
    EngineError::new("invalid_emg", reason)
}

fn parse(bytes: &[u8]) -> Result<BTreeMap<String, Vec<(f64, f64)>>> {
    if bytes.len() > 4 * 1024 * 1024 {
        return Err(invalid("The dataset exceeds the 4 MiB EMG analysis limit."));
    }
    let mut lines = std::str::from_utf8(bytes)
        .map_err(|_| invalid("Use UTF-8 CSV."))?
        .trim_start_matches('\u{feff}')
        .lines();
    if lines.next().map(str::trim) != Some("condition,time_s,amplitude_mv") {
        return Err(invalid(
            "Expected the CSV header condition,time_s,amplitude_mv.",
        ));
    }
    let mut samples: BTreeMap<String, Vec<_>> = BTreeMap::new();
    for line in lines {
        let mut fields = line.split(',').map(str::trim);
        let label = fields.next().unwrap_or_default();
        if label.is_empty()
            || label.len() > 64
            || !label
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b" _-".contains(&c))
        {
            return Err(invalid("Use a short condition name containing letters, numbers, spaces, underscores or hyphens."));
        }
        let number = |field: Option<&str>| {
            field
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|n| n.is_finite())
                .ok_or_else(|| invalid("Each row requires finite seconds and millivolts."))
        };
        let time = number(fields.next())?;
        let amplitude = number(fields.next())?;
        if fields.next().is_some() || !(0.0..=1e9).contains(&time) || amplitude.abs() > 1e6 {
            return Err(invalid(
                "A sample has extra columns or exceeds the seconds or millivolts bounds.",
            ));
        }
        if !samples.contains_key(label) && samples.len() >= 16 {
            return Err(invalid("Use at most 16 conditions per dataset."));
        }
        let rows = samples.entry(label.to_owned()).or_default();
        if rows.len() >= MAX_SAMPLES {
            return Err(invalid("Use at most 4096 samples per condition."));
        }
        if let Some(&(previous, _)) = rows.last() {
            let dt: f64 = time - previous;
            if !(1e-9..=1e3).contains(&dt) {
                return Err(invalid("Each condition needs increasing timestamps with a positive measurable sample interval."));
            }
            if rows.len() >= 2 {
                let reference: f64 = rows[1].0 - rows[0].0;
                if (dt - reference).abs() > reference * 1e-3 {
                    return Err(invalid(
                        "Sampling intervals within a condition must be uniform within 0.1%.",
                    ));
                }
            }
        }
        rows.push((time, amplitude));
    }
    if samples.is_empty() || samples.values().any(|rows| rows.len() < WINDOW) {
        return Err(invalid(
            "Each condition needs at least 32 consecutive samples.",
        ));
    }
    Ok(samples)
}

fn rms(rows: &[(f64, f64)]) -> f64 {
    (rows.iter().map(|&(_, a)| a * a).sum::<f64>() / rows.len() as f64).sqrt()
}

// Cross-check each value through the stable Euclidean norm, including zero and
// signed samples. This follows a different floating-point reduction from rms().
fn cross_check(rows: &[(f64, f64)], primary: f64) -> Result<()> {
    let norm = rows.iter().fold(0.0_f64, |norm, &(_, a)| norm.hypot(a));
    let other = norm / (rows.len() as f64).sqrt();
    if (other - primary).abs() > 1e-12 * primary.abs().max(1.0) {
        return Err(EngineError::new(
            "reproduction_failed",
            "Independent RMS reductions disagreed.",
        ));
    }
    Ok(())
}

fn measure(input: Receipt, bytes: &[u8], synthetic: bool) -> Result<Measurement> {
    let mut conditions = BTreeMap::new();
    for (label, rows) in parse(bytes)? {
        let rms_mv = rms(&rows);
        cross_check(&rows, rms_mv)?;
        let mut window_rms_mv = Vec::new();
        for window in rows.as_chunks::<WINDOW>().0 {
            let value = rms(window);
            cross_check(window, value)?;
            window_rms_mv.push(value);
        }
        conditions.insert(
            label,
            Condition {
                samples: rows.len(),
                sampling_hz: 1.0 / (rows[1].0 - rows[0].0),
                rms_mv,
                mean_absolute_mv: rows.iter().map(|&(_, a)| a.abs()).sum::<f64>()
                    / rows.len() as f64,
                window_rms_mv,
                trailing_samples_outside_windows: rows.len() % WINDOW,
            },
        );
    }
    Ok(Measurement {
        schema_version: 1,
        input,
        synthetic,
        window_samples: WINDOW,
        conditions,
    })
}

fn json(value: &impl Serialize) -> Result<Vec<u8>> {
    serde_json::to_vec(value).map_err(|_| invalid("The measured results could not be serialized."))
}

fn kind(synthetic: bool) -> &'static str {
    if synthetic {
        "operator-labelled synthetic"
    } else {
        "operator-labelled measured"
    }
}

pub fn analyze(
    store: &DesktopStore,
    project: &str,
    input: &Pin,
    synthetic: bool,
) -> Result<Output> {
    analyze_while(store, project, input, synthetic, || Ok(()))
}

/// Check the owning host's deadline and cancellation before committing any measured editions.
pub fn analyze_while(
    store: &DesktopStore,
    project: &str,
    input: &Pin,
    synthetic: bool,
    active: impl Fn() -> Result<()>,
) -> Result<Output> {
    active()?;
    let (input, bytes) = input.open(store, project)?;
    if input.media_type != "text/csv" {
        return Err(invalid("Select a registered text/csv edition."));
    }
    let measurement = measure(input.clone(), &bytes, synthetic)?;
    active()?;
    let mut summary = format!("EMG time-domain measurements ({} data). RMS in mV, per condition. No filtering or baseline subtraction.\n", kind(synthetic));
    let mut csv = String::from("condition,window_index,window_samples,rms_mv\n");
    let max = measurement
        .conditions
        .values()
        .map(|c| c.rms_mv)
        .fold(0.0_f64, f64::max);
    let height = 40 + 32 * measurement.conditions.len();
    let mut svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 720 {height}"><title>Condition RMS amplitude in millivolts</title><text x="12" y="22">EMG RMS (mV), {} data</text>"#,
        kind(synthetic)
    );
    for (i, (label, c)) in measurement.conditions.iter().enumerate() {
        summary.push_str(&format!("{label}: RMS {:.8} mV, mean absolute {:.8} mV, {} samples at {:.4} Hz, {} nonoverlapping 32-sample windows, {} trailing samples excluded from window metrics only.\n",c.rms_mv,c.mean_absolute_mv,c.samples,c.sampling_hz,c.window_rms_mv.len(),c.trailing_samples_outside_windows));
        let top = 34 + i * 32;
        let width = if max > 0.0 {
            160.0 * c.rms_mv / max
        } else {
            0.0
        };
        svg.push_str(&format!(r#"<text x="12" y="{}">{}</text><rect x="425" y="{top}" width="{width:.4}" height="12" fill="steelblue"/><text x="592" y="{}">{:.5} mV</text>"#,top+12,label,top+12,c.rms_mv));
        for (window, value) in c.window_rms_mv.iter().enumerate() {
            csv.push_str(&format!("{label},{window},{WINDOW},{value}\n"));
        }
    }
    svg.push_str("</svg>");
    let verification = json(&serde_json::json!({
        "input": input, "synthetic":synthetic, "scope":"Full-condition and 32-sample window RMS only",
        "primary":"sqrt(mean(x*x))", "cross_check":"iterated hypot(x)/sqrt(n)",
        "relative_tolerance":1e-12, "absolute_tolerance":1e-12,"matched":true,
        "independent_reviewer_session":false, "research_claims_verified":false
    }))?;
    let metrics = json(&measurement)?;
    let editions = [
        Publication {
            name: "emg-metrics.json",
            media_type: "application/json",
            bytes: &metrics,
        },
        Publication {
            name: "emg-condition-rms.svg",
            media_type: "image/svg+xml",
            bytes: svg.as_bytes(),
        },
        Publication {
            name: "emg-computation-check.json",
            media_type: "application/json",
            bytes: &verification,
        },
        Publication {
            name: "emg-summary.txt",
            media_type: "text/plain",
            bytes: summary.as_bytes(),
        },
        Publication {
            name: "emg-windows.csv",
            media_type: "text/csv",
            bytes: csv.as_bytes(),
        },
    ];
    active()?;
    let [metrics, figure, verification, summary, windows] = store
        .publish_bundle_checked(project, None, &editions, active)?
        .try_into()
        .map_err(|_| invalid("Missing EMG publication."))?;
    Ok(Output {
        input,
        metrics,
        figure,
        verification,
        summary,
        windows,
    })
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hypothesis {
    pub source: Pin,
    pub condition: String,
    pub expected_mean_rms_mv: f64,
    pub tolerance_mv: f64,
    pub worker: String,
    pub reviewer: String,
    pub goal: String,
}

pub fn make_plan(
    store: &DesktopStore,
    project: &str,
    model: &str,
    spec: Hypothesis,
) -> Result<Receipt> {
    let (metrics, bytes) = spec.source.open(store, project)?;
    if metrics.name != "emg-metrics.json" || metrics.media_type != "application/json" {
        return Err(invalid("Choose an EMG measurement edition."));
    }
    let saved: Measurement =
        serde_json::from_slice(&bytes).map_err(|_| invalid("Invalid measured edition."))?;
    let (source, data) = Pin::from(&saved.input).open(store, project)?;
    if source != saved.input || source.media_type != "text/csv" {
        return Err(invalid(
            "The EMG source edition does not match the measurement.",
        ));
    }
    let actual = measure(source.clone(), &data, saved.synthetic)?;
    if json(&actual)? != bytes {
        return Err(invalid(
            "Recomputed conditions differ from the selected measurement.",
        ));
    }
    let condition = actual
        .conditions
        .get(&spec.condition)
        .ok_or_else(|| invalid("Unknown EMG condition."))?;
    let input = PlanInput {
        goal: spec.goal,
        units: "mV RMS per 32-sample window".into(),
        values: condition.window_rms_mv.clone(),
        expected_mean: spec.expected_mean_rms_mv,
        tolerance: spec.tolerance_mv,
        worker: spec.worker,
        reviewer: spec.reviewer,
        model: model.into(),
        synthetic: actual.synthetic,
    };
    trial::plan_with_origin(
        store,
        project,
        input,
        Some(Origin {
            dataset: source,
            analysis: metrics,
            condition: spec.condition,
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use athena_storage::{BotDraft, BotRole};

    fn csv() -> String {
        let mut text = String::from("condition,time_s,amplitude_mv\r\n");
        for i in 0..65 {
            let sign = if i % 2 == 0 { 1 } else { -1 };
            for (label, factor) in [("rest", 1), ("active", 4)] {
                text.push_str(&format!(
                    "{label},{:.4},{}\r\n",
                    i as f64 / 1000.0,
                    sign * factor
                ));
            }
        }
        text
    }

    #[test]
    fn rejects_malformed_rows_and_irregular_or_insufficient_observations() {
        let good = csv();
        for bad in [
            good.replace("0.0010", "0.0015"),
            good.replace("0.0020", "0.0010"),
            good.replace(",1\r", ",NaN\r"),
            good.replace("rest", "<rect>"),
            good.replace("amplitude_mv", "amplitude_uv"),
            good.lines().take(12).collect::<Vec<_>>().join("\n"),
        ] {
            assert!(parse(bad.as_bytes()).is_err());
        }
    }

    #[test]
    fn rms_receipts_persist_and_the_trial_recomputes_from_the_exact_source() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("private/study.db");
        let store = DesktopStore::open(&path, None).unwrap();
        store.create_project("study", "Study").unwrap();
        store.create_project("other", "Other").unwrap();
        let input = store
            .publish(
                "study",
                "measurement.csv",
                "text/csv",
                None,
                csv().as_bytes(),
            )
            .unwrap();
        let output = analyze(&store, "study", &Pin::from(&input), true).unwrap();
        let (_, data) = Pin::from(&output.metrics).open(&store, "study").unwrap();
        let metrics: Measurement = serde_json::from_slice(&data).unwrap();
        assert!(metrics.synthetic);
        assert_eq!(metrics.conditions["active"].rms_mv, 4.0);
        assert_eq!(metrics.conditions["rest"].window_rms_mv, vec![1.0, 1.0]);
        assert_eq!(
            metrics.conditions["rest"].trailing_samples_outside_windows,
            1
        );
        assert_eq!(metrics.conditions["active"].sampling_hz, 1000.0);
        assert_eq!(
            store
                .publications_page("study", None)
                .unwrap()
                .editions
                .len(),
            6
        );
        for (id, role) in [("worker", BotRole::Worker), ("reviewer", BotRole::Reviewer)] {
            store
                .create_bot(
                    "study",
                    id,
                    BotDraft {
                        name: id,
                        role,
                        instructions: "",
                        enabled: true,
                    },
                )
                .unwrap();
        }
        let plan = |source| Hypothesis {
            source,
            condition: "active".into(),
            expected_mean_rms_mv: 3.0,
            tolerance_mv: 0.01,
            worker: "worker".into(),
            reviewer: "reviewer".into(),
            goal: "Test active RMS".into(),
        };
        let pin = Pin::from(&output.metrics);
        let spec = make_plan(&store, "study", "local", plan(pin.clone())).unwrap();
        assert!(make_plan(&store, "other", "local", plan(pin.clone())).is_err());
        let mut bad = pin;
        bad.sha256 = "0".repeat(64);
        assert!(make_plan(&store, "study", "local", plan(bad)).is_err());
        drop(store);
        let reopened = DesktopStore::open_existing(&path).unwrap();
        let (_, saved) = trial::load_plan(&reopened, "study", spec.version).unwrap();
        assert_eq!(saved.input.values, vec![4.0, 4.0]);
        assert_eq!(saved.input.expected_mean, 3.0);
        assert_eq!(saved.emg_origin.unwrap().dataset, input);
        assert_eq!(
            Pin::from(&output.windows)
                .open(&reopened, "study")
                .unwrap()
                .0,
            output.windows
        );
    }
}
