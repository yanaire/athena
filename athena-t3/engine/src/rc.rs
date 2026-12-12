//! Run Athena's native, bounded ideal RC search inside the conversation's store.
//! Only the verified data and concise report enter the public output ledger.
use athena_core::EngineError;
use athena_research::autonomous::{
    study::cancelled, verification::verify_input_digest, AutonomousMissionSpec, DurableMission,
    EvaluationMetric, JournalEvent, ProviderRouter, Range, RcBounds, RunStatus, StopReason,
};
use athena_runtime::CancellationToken;
use athena_storage::{
    publication::{Publication, Receipt},
    DesktopStore,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::fmt::Write;

type Result<T> = std::result::Result<T, EngineError>;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    target_hz: f64,
    tolerance_hz: Option<f64>,
    resistance_ohm: Option<[f64; 2]>,
    capacitance_f: Option<[f64; 2]>,
}

fn invalid() -> EngineError {
    EngineError::new("research_input", "Use targetHz > 0, optional toleranceHz >= 0, and positive [min,max] ranges for resistanceOhm and capacitanceF.")
}

fn spec(input: &Value) -> Result<AutonomousMissionSpec> {
    if input
        .as_object()
        .is_some_and(|fields| fields.values().any(Value::is_null))
    {
        return Err(invalid());
    }
    let r: Request = serde_json::from_value(input.clone()).map_err(|_| invalid())?;
    let [r_min, r_max] = r.resistance_ohm.unwrap_or([100., 100_000.]);
    let [c_min, c_max] = r.capacitance_f.unwrap_or([1e-9, 1e-5]);
    let mut spec = AutonomousMissionSpec::rc_low_pass(
        r.target_hz,
        r.tolerance_hz.unwrap_or(r.target_hz * 0.01),
        RcBounds {
            resistance_ohm: Range {
                min: r_min,
                max: r_max,
            },
            capacitance_f: Range {
                min: c_min,
                max: c_max,
            },
        },
    );
    spec.max_iterations = 6;
    spec.budget_limit = u64::from(spec.max_iterations) * 6; // planner, two proposers and three verifiers
    spec.time_limit_ms = 30_000;
    spec.validate().map_err(|_| invalid())?;
    Ok(spec)
}

pub(crate) fn preview(input: &Value) -> Result<String> {
    let spec = spec(input)?;
    let EvaluationMetric::RcCutoff { target_hz } = spec.metric;
    let r = spec.bounds.resistance_ohm;
    let c = spec.bounds.capacitance_f;
    Ok(format!(
        "이상적인 RC 저역 통과 필터의 차단 주파수를 로컬에서 시뮬레이션할까요?\n목표 {target_hz} Hz · 허용 오차 ±{} Hz\n저항 {}–{} Ω · 정전 용량 {:e}–{:e} F\n최대 {}회, 회당 후보 3개를 각각 17개 주파수에서 계산하고 검증 결과를 저장합니다. 실물 측정은 포함하지 않습니다.",
        spec.stopping.absolute_tolerance_hz, r.min, r.max, c.min, c.max, spec.max_iterations
    ))
}

fn unverified() -> EngineError {
    EngineError::new("invalid_rc_evidence", "The RC sweep could not be verified.")
}

pub(crate) async fn execute(
    store: &DesktopStore,
    project: &str,
    input: &Value,
    cancel: &CancellationToken,
) -> Result<(Value, Vec<Receipt>)> {
    let check = || {
        if cancel.is_cancelled() {
            Err(cancelled())
        } else {
            Ok(())
        }
    };
    check()?;
    let mut mission = DurableMission::create(store, project, "chat", spec(input)?)?;
    mission.start(store, cancel)?;
    // rc_low_pass pins every role (including verification) to the local evaluator.
    let router = ProviderRouter::default();
    while mission.advance(store, &router).await? == RunStatus::Running {
        check()?;
    }
    check()?;
    let engine = mission.engine().ok_or_else(unverified)?;
    let result = engine.result()?.ok_or_else(unverified)?;
    if !matches!(
        result.reason,
        StopReason::ToleranceMet | StopReason::IterationLimit | StopReason::BudgetLimit
    ) {
        return Err(unverified());
    }
    let winner = result.winner.ok_or_else(unverified)?;
    let EvaluationMetric::RcCutoff { target_hz } = engine.spec().metric;
    let tolerance = engine.spec().stopping.absolute_tolerance_hz;
    let entries = engine.blackboard().entries();
    let mut rows = String::from(
        "candidate,cutoff_hz,target_hz,absolute_error_hz,resistance_ohm,capacitance_f,verified\n",
    );
    let mut count = 0;
    for entry in entries {
        let JournalEvent::VerifierVerdict {
            evaluation,
            accepted,
            ..
        } = entry.event
        else {
            continue;
        };
        let Some(JournalEvent::DeterministicEvaluation {
            candidate,
            measurement,
        }) = entries.get(evaluation).map(|e| &e.event)
        else {
            return Err(unverified());
        };
        let Some(JournalEvent::Candidate { parameters, .. }) =
            entries.get(*candidate).map(|e| &e.event)
        else {
            return Err(unverified());
        };
        if !accepted
            || !engine.spec().bounds.contains(*parameters)
            || engine.spec().metric.evaluate(*parameters)? != *measurement
        {
            return Err(unverified());
        }
        count += 1;
        writeln!(
            rows,
            "{count},{},{target_hz},{},{},{},true",
            measurement.cutoff_hz,
            measurement.absolute_error_hz,
            parameters.resistance_ohm,
            parameters.capacitance_f
        )
        .expect("writing to a String");
    }

    // Pin the actual response measured for this candidate in the mission journal.
    let trace = mission.artifact(store, winner.candidate)?;
    let (stored, bytes) = store.publication(project, &trace.name, trace.version)?;
    verify_input_digest(&bytes, &trace.sha256)?;
    let artifact: Value = serde_json::from_slice(&bytes).map_err(|_| unverified())?;
    if stored != trace
        || artifact["candidate_sha256"] != entries[winner.candidate].sha256
        || artifact["execution"]["tool_id"] != "ideal-rc-response"
    {
        return Err(unverified());
    }
    let response = artifact["trace_csv"].as_str().ok_or_else(unverified)?;
    verify_input_digest(
        response.as_bytes(),
        artifact["execution"]["trace_sha256"]
            .as_str()
            .ok_or_else(unverified)?,
    )?;

    let r = winner.parameters.resistance_ohm;
    let c = winner.parameters.capacitance_f;
    let hz = winner.measurement.cutoff_hz;
    let error = winner.measurement.absolute_error_hz;
    let met = error <= tolerance;
    let summary = json!({
        "method": "Ideal RC low-pass simulation",
        "targetHz": target_hz,
        "toleranceHz": tolerance,
        "resistanceOhm": r,
        "capacitanceF": c,
        "cutoffHz": hz,
        "absoluteErrorHz": error,
        "verified": true,
        "toleranceMet": met,
        "iterations": result.iterations_completed,
        "candidates": count,
        "bounds": engine.spec().bounds,
        "stopReason": result.reason,
        "journalSha256": result.journal_sha256,
    });
    let measurements = serde_json::to_vec_pretty(&summary).map_err(|_| unverified())?;
    let report = format!(
        "# RC 저역 통과 필터 설계\n\n목표 {target_hz} Hz · 허용 오차 ±{tolerance} Hz · {}\n\n총 {}회에 걸쳐 후보 {count}개를 검증했습니다. 오차가 가장 작은 조합은 저항 {r} Ω과 정전 용량 {c:e} F입니다.\n\n- 차단 주파수 {hz} Hz\n- 절대 오차 {error:e} Hz\n\n각 후보의 17개 주파수 응답에서 전력 이득이 0.5인 지점을 찾고 이론식 1/(2πRC)으로 교차 확인했습니다. 이상적인 소자 모델을 사용하므로 실제 부품의 허용 오차와 기생 성분은 반영되지 않습니다.\n",
        if met { "목표 충족" } else { "목표 미충족" }, result.iterations_completed
    );
    let editions = [
        Publication {
            name: "rc_candidates.csv",
            media_type: "text/csv",
            bytes: rows.as_bytes(),
        },
        Publication {
            name: "rc_measurements.json",
            media_type: "application/json",
            bytes: &measurements,
        },
        Publication {
            name: "rc_design.md",
            media_type: "text/markdown",
            bytes: report.as_bytes(),
        },
        Publication {
            name: "rc_response.csv",
            media_type: "text/csv",
            bytes: response.as_bytes(),
        },
    ];
    Ok((
        summary,
        store.publish_bundle_checked(project, None, &editions, check)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (tempfile::TempDir, DesktopStore) {
        let tmp = tempfile::tempdir().unwrap();
        let store = DesktopStore::open(&tmp.path().join("rc/native.db"), None).unwrap();
        store
            .create_project_with_setup("lab", "RC", None, Some(("chat", "Chat")))
            .unwrap();
        (tmp, store)
    }

    #[test]
    fn preview_freezes_defaults_and_rejects_unbounded_or_unknown_inputs() {
        let prompt = preview(&json!({"targetHz":1000})).unwrap();
        assert!(prompt.contains("±10 Hz") && prompt.contains("17개"));
        for invalid in [
            json!({"targetHz":0}),
            json!({"targetHz":100,"toleranceHz":-1}),
            json!({"targetHz":100,"resistanceOhm":null}),
            json!({"targetHz":100,"resistanceOhm":[10,1]}),
            json!({"targetHz":100,"capacitanceF":[0,1]}),
            json!({"targetHz":100,"maxIterations":9999}),
        ] {
            assert!(preview(&invalid).is_err());
        }
    }

    #[tokio::test]
    async fn real_sweep_preserves_measurements_and_exports_in_a_paper() {
        let (dir, store) = fixture();
        let cancel = CancellationToken::new();
        let (result, receipts) = execute(&store, "lab", &json!({"targetHz":1000}), &cancel)
            .await
            .unwrap();
        assert_eq!(result["verified"], true);
        assert_eq!(result["toleranceMet"], true);
        let cutoff = result["cutoffHz"].as_f64().unwrap();
        assert!((cutoff - 1000.).abs() <= 10.);
        let trace = |name: &str| {
            let receipt = receipts.iter().find(|r| r.name == name).unwrap();
            let (stored, bytes) = store.publication("lab", name, receipt.version).unwrap();
            assert_eq!(&stored, receipt);
            String::from_utf8(bytes).unwrap()
        };
        let response = trace("rc_response.csv");
        assert_eq!(response.lines().count(), 18);
        let (hz, gain) = response.lines().nth(9).unwrap().split_once(',').unwrap();
        assert_eq!(hz.parse::<f64>().unwrap(), cutoff);
        assert!((gain.parse::<f64>().unwrap() - 0.5).abs() < 1e-12);
        let rows = trace("rc_candidates.csv");
        assert_eq!(
            rows.lines().count() - 1,
            result["candidates"].as_u64().unwrap() as usize
        );
        assert!(rows.lines().skip(1).all(|line| line.ends_with(",true")));
        let prose = "This design was checked against an ideal first-order model only.";
        let paper = json!({"title":"RC sweep","abstract":prose,"introduction":prose,"related_work":prose,"methods":prose,"results_analysis":prose,"discussion":prose,"limitations":prose,"conclusion":prose});
        let bundle =
            crate::manuscript::publish(&store, "lab", "RC cutoff", paper, None, &receipts, &cancel)
                .unwrap();
        let archive = bundle.iter().find(|r| r.name == "project.athena").unwrap();
        let (_, bytes) = store
            .publication("lab", &archive.name, archive.version)
            .unwrap();
        let path = dir.path().canonicalize().unwrap().join(&archive.name);
        std::fs::write(&path, bytes).unwrap();
        let preview = athena_storage::research_bundle::preview_bundle(&path).unwrap();
        assert_eq!(preview.manifest.expected_metrics["rc.v1.cutoffHz"], cutoff);
        for receipt in receipts {
            assert_eq!(
                preview.manifest.entries[&receipt.name].artifact.sha256,
                receipt.sha256
            );
        }
    }

    #[tokio::test]
    async fn unreachable_target_is_distinguished_from_an_unverified_measurement() {
        let (_dir, store) = fixture();
        let input = json!({"targetHz":1000,"resistanceOhm":[1000,1000],"capacitanceF":[1e-6,1e-6]});
        let cancel = CancellationToken::new();
        cancel.cancel();
        assert!(execute(&store, "lab", &input, &cancel).await.is_err());
        assert!(store
            .latest_publication("lab", "rc_response.csv")
            .unwrap()
            .is_none());
        let (result, _) = execute(&store, "lab", &input, &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(result["verified"], true);
        assert_eq!(result["toleranceMet"], false);
        assert_eq!(result["iterations"], 6);
        assert_eq!(result["candidates"], 18);
    }
}
