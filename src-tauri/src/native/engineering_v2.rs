//! Engineering / Optimize host boundary. Wave 8 registers the commands.
#![forbid(unsafe_code)]
#![allow(dead_code)] // Central invocation registration belongs to the desktop integration wave.

use super::{host, require_selected_project, research_api::workflow, Result};
use athena_core::EngineError;
use athena_runtime::{engineering_v2_harness::*, CancellationToken};
use athena_storage::DesktopStore;
use std::future::Future;
use tauri::AppHandle;

pub(crate) struct EngineeringV2Service<'a> {
    store: &'a DesktopStore,
}

impl<'a> EngineeringV2Service<'a> {
    pub(crate) fn new(store: &'a DesktopStore) -> Self {
        Self { store }
    }

    pub(crate) async fn capabilities(&self, project: &str) -> Result<Vec<CapabilitySummary>> {
        require_selected_project(self.store, project)?;
        Ok(capabilities().await)
    }

    pub(crate) async fn plan(
        &self,
        project: &str,
        objective: &ResearchObjective,
    ) -> Result<EngineeringPlan> {
        require_selected_project(self.store, project)?;
        if project != objective.project_id {
            return Err(EngineError::new(
                "project_mismatch",
                "Objective belongs to a different project.",
            ));
        }
        plan_objective(objective).await
    }

    /// The caller supplies the native confirmation dialog. The renderer supplies
    /// only the digest it displayed. Both checks must succeed.
    pub(crate) async fn execute<F: Future<Output = Result<()>>>(
        &self,
        project: &str,
        plan: &EngineeringPlan,
        approved_sha256: Option<&str>,
        confirm: impl FnOnce(String) -> F,
        cancel: &CancellationToken,
    ) -> Result<HarnessExecutionOutcome> {
        require_selected_project(self.store, project)?;
        plan.check(project, approved_sha256.unwrap_or_default())?;
        let preview = serde_json::to_string_pretty(plan).map_err(|_| {
            EngineError::new("engineering_input", "Cannot display the approval preview.")
        })?;
        confirm(format!("Execute this engineering plan once?\n\n{preview}")).await?;
        require_selected_project(self.store, project)?;
        let grant = approve_plan(plan, project, "desktop-operator")?;
        execute_approved_plan(self.store, plan, &grant, cancel).await
    }

    pub(crate) fn receipts(&self, project: &str) -> Result<Vec<HarnessExecutionOutcome>> {
        require_selected_project(self.store, project)?;
        load_receipts(self.store, project)
    }
}

#[tauri::command]
pub(crate) async fn native_engineering_v2_capabilities(
    app: AppHandle,
    project_id: String,
) -> Result<Vec<CapabilitySummary>> {
    EngineeringV2Service::new(&host(&app)?.store)
        .capabilities(&project_id)
        .await
}

#[tauri::command]
pub(crate) async fn native_engineering_v2_plan(
    app: AppHandle,
    project_id: String,
    objective: ResearchObjective,
) -> Result<EngineeringPlan> {
    EngineeringV2Service::new(&host(&app)?.store)
        .plan(&project_id, &objective)
        .await
}

#[tauri::command]
pub(crate) async fn native_engineering_v2_execute(
    app: AppHandle,
    project_id: String,
    session_id: String,
    objective: ResearchObjective,
    approved_sha256: Option<String>,
) -> Result<HarnessExecutionOutcome> {
    let owner = host(&app)?;
    workflow::require_selection(&owner.store, &project_id, &session_id)?;
    let slot = owner.reserve(&session_id)?;
    let service = EngineeringV2Service::new(&owner.store);
    let plan = service.plan(&project_id, &objective).await?;
    service
        .execute(
            &project_id,
            &plan,
            approved_sha256.as_deref(),
            |message| async {
                workflow::confirm(&app, message).await?;
                workflow::require_selection(&owner.store, &project_id, &session_id)
            },
            &slot.cancel,
        )
        .await
}

#[tauri::command]
pub(crate) fn native_engineering_v2_receipts(
    app: AppHandle,
    project_id: String,
) -> Result<Vec<HarnessExecutionOutcome>> {
    EngineeringV2Service::new(&host(&app)?.store).receipts(&project_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use athena_core::engineering::ExecutionStatus;
    use athena_tooling::{engineering_v2::*, plugins::sha256};
    use serde_json::json;
    use tempfile::TempDir;

    const PROJECT: &str = "engineering-lab";
    fn fixture() -> (TempDir, DesktopStore) {
        let temp = tempfile::tempdir().unwrap();
        let store = super::super::open_test_store(temp.path());
        store.create_project("other", "Other").unwrap();
        store.create_project(PROJECT, "Engineering").unwrap();
        (temp, store)
    }
    fn circuit(rlc: bool) -> EngineeringTask {
        use SiUnit::*;
        let q = PhysicalQuantity::new;
        EngineeringTask::RcRlcCircuit(CircuitInput {
            resistance: q(if rlc { 50. } else { 1000. }, Ohm),
            capacitance: q(1e-6, Farad),
            inductance: rlc.then(|| q(0.01, Henry)),
            start_frequency: q(1., Hertz),
            stop_frequency: q(100_000., Hertz),
        })
    }
    fn objective(task: EngineeringTask) -> ResearchObjective {
        ResearchObjective {
            project_id: PROJECT.into(),
            objective: match task {
                EngineeringTask::RcRlcCircuit(_) => {
                    "Measure the capacitor response across the sweep."
                }
                EngineeringTask::BiomedicalSignal(_) => {
                    "Measure the SNR gain of the synthetic signal."
                }
                EngineeringTask::ParametricCadStl(_) => "Verify the box volume and topology.",
                EngineeringTask::ReproducibleMl(_) => {
                    "Verify held-out Iris classification accuracy."
                }
            }
            .into(),
            task,
        }
    }

    async fn live(
        store: &DesktopStore,
        objective: &ResearchObjective,
    ) -> Option<HarnessExecutionOutcome> {
        let service = EngineeringV2Service::new(store);
        let plan = service.plan(PROJECT, objective).await.unwrap();
        let required = objective.task.workflow().required_tools();
        let missing: Vec<_> = required
            .iter()
            .filter(|name| {
                !plan
                    .capabilities
                    .iter()
                    .any(|c| c.name == **name && c.status == InstallationStatus::Available)
            })
            .collect();
        if !missing.is_empty() {
            assert!(
                std::env::var_os("ATHENA_REQUIRE_LIVE_SCIENCE").is_none(),
                "Required solver unavailable: {missing:?}, inventory {:?}",
                plan.capabilities
            );
            eprintln!(
                "Skipping {} on minimal host: {missing:?}",
                objective.task.workflow().id()
            );
            return None;
        }
        let run = service
            .execute(
                PROJECT,
                &plan,
                Some(&plan.plan_sha256),
                |preview| {
                    assert!(preview.contains(&plan.plan_sha256));
                    async { Ok(()) }
                },
                &CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(
            run.receipt.status,
            ExecutionStatus::Completed,
            "{:?}",
            run.verification
        );
        assert_eq!(run.verification.status, VerificationStatus::Verified);
        assert_eq!(run.receipt.exit_code, Some(0));
        assert_eq!(run.artifacts.len(), run.editions.len());
        assert!(!run.editions.is_empty());
        for (artifact, pin) in run.artifacts.iter().zip(&run.editions) {
            let (actual, bytes) = store.publication(PROJECT, &pin.name, pin.version).unwrap();
            assert_eq!(&actual, pin);
            assert_eq!(sha256(&bytes), artifact.sha256);
            assert_eq!(actual.sha256, artifact.sha256);
            if pin.media_type == "image/png" {
                assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
            }
        }
        println!(
            "{} {} / editions {:?}",
            objective.task.workflow().id(),
            run.verification.metrics,
            run.editions
                .iter()
                .map(|p| (&p.name, p.size))
                .collect::<Vec<_>>()
        );
        Some(run)
    }

    #[tokio::test]
    async fn circuit_restart_and_reproduction() {
        let (temp, store) = fixture();
        let Some(first) = live(&store, &objective(circuit(false))).await else {
            return;
        };
        assert!(first.editions.iter().any(|e| e.name.ends_with("-bode.png")));
        let m = &first.verification.metrics;
        assert!(
            (m["rc_pole_hz"].as_f64().unwrap() - m["measured_cutoff_hz"].as_f64().unwrap()).abs()
                < 0.01
        );
        drop(store);
        let store = super::super::open_test_store(temp.path());
        let history = EngineeringV2Service::new(&store).receipts(PROJECT).unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].editions, first.editions);
        assert_eq!(history[0].receipt, first.receipt);
        let repeat = live(&store, &history[0].plan.objective).await.unwrap();
        assert_eq!(repeat.verification.metrics, first.verification.metrics);
        assert_eq!(repeat.plan.plan_sha256, first.plan.plan_sha256);
        assert_ne!(repeat.receipt.receipt_id, first.receipt.receipt_id);
        assert_eq!(repeat.receipt.output_digests, first.receipt.output_digests);
        let rlc = live(&store, &objective(circuit(true))).await.unwrap();
        assert!(
            rlc.verification.metrics["max_step_error_v"]
                .as_f64()
                .unwrap()
                < 0.01
        );
        store.select_project("other").unwrap();
        let service = EngineeringV2Service::new(&store);
        assert!(service.receipts(PROJECT).is_err());
        assert!(service.receipts("other").unwrap().is_empty());
    }

    #[tokio::test]
    async fn biomedical_scipy() {
        use SiUnit::*;
        let (_dir, store) = fixture();
        let q = PhysicalQuantity::new;
        let task = EngineeringTask::BiomedicalSignal(SignalInput {
            sampling_rate: q(1000., Hertz),
            duration: q(4., Second),
            amplitude: q(0.001, Volt),
        });
        if let Some(run) = live(&store, &objective(task)).await {
            assert_eq!(run.verification.metrics["samples"], 4000);
            assert!(run.verification.metrics["snr_gain_db"].as_f64().unwrap() > 10.);
            assert_eq!(run.editions.len(), 3);
        }
    }

    #[tokio::test]
    async fn parametric_stl() {
        use SiUnit::*;
        let (_dir, store) = fixture();
        let q = PhysicalQuantity::new;
        let task = EngineeringTask::ParametricCadStl(CadInput {
            dimensions: [q(0.04, Meter), q(25., Millimeter), q(12., Millimeter)],
        });
        if let Some(run) = live(&store, &objective(task)).await {
            assert_eq!(run.verification.metrics["watertight"], true);
            assert_eq!(run.verification.metrics["volume_mm3"], 12000.);
            assert_eq!(run.editions[0].media_type, "model/stl");
            let cad = run
                .capabilities
                .iter()
                .find(|c| c.name == "freecadcmd")
                .unwrap();
            if cad.binary_path.is_none() {
                assert_eq!(cad.status, InstallationStatus::NotInstalled);
            }
            println!("freecadcmd {:?}", cad.status);
        }
    }

    #[tokio::test]
    async fn reproducible_ml() {
        let (_dir, store) = fixture();
        if let Some(run) = live(
            &store,
            &objective(EngineeringTask::ReproducibleMl(MlInput { seed: 42 })),
        )
        .await
        {
            let m = run.verification.metrics;
            assert_eq!(m["overlap"], 0);
            assert_eq!(m["identical_runs"], 2);
            assert_eq!(
                m["confusion_matrix"],
                json!([[10, 0, 0], [0, 9, 1], [0, 1, 9]])
            );
        }
    }

    #[tokio::test]
    async fn units_and_approval_fail_closed() {
        let (_dir, store) = fixture();
        let service = EngineeringV2Service::new(&store);
        let mut input = objective(circuit(false));
        if let EngineeringTask::RcRlcCircuit(ref mut i) = input.task {
            i.capacitance.unit = SiUnit::Ohm;
        }
        assert_eq!(
            service.plan(PROJECT, &input).await.unwrap_err().code,
            "engineering_input"
        );
        let plan = service
            .plan(PROJECT, &objective(circuit(false)))
            .await
            .unwrap();
        let cancel = CancellationToken::new();
        for sha in [None, Some("wrong")] {
            assert_eq!(
                service
                    .execute(
                        PROJECT,
                        &plan,
                        sha,
                        |_| async { panic!("bad preview reached dialog") },
                        &cancel
                    )
                    .await
                    .unwrap_err()
                    .code,
                "engineering_permission"
            );
        }
        assert_eq!(
            service
                .execute(
                    PROJECT,
                    &plan,
                    Some(&plan.plan_sha256),
                    |_| async { Err(EngineError::new("approval_declined", "Declined.")) },
                    &cancel
                )
                .await
                .unwrap_err()
                .code,
            "approval_declined"
        );
        let grant = approve_plan(&plan, PROJECT, "tester").unwrap();
        assert!(approve_plan(&plan, "other", "tester").is_err());
        let mut changed = plan.clone();
        changed.objective.objective.push('!');
        assert!(execute_approved_plan(&store, &changed, &grant, &cancel)
            .await
            .is_err());
        changed.objective.project_id = "other".into();
        let other_plan = plan_objective(&changed.objective).await.unwrap();
        assert!(execute_approved_plan(&store, &other_plan, &grant, &cancel)
            .await
            .is_err());
        assert!(service.receipts(PROJECT).unwrap().is_empty());
        assert_eq!(isolation_status("windows"), "unsupported");
    }
    // Headless transport for the DOM suite. Production approval always uses the native dialog.
    #[tokio::test]
    async fn renderer_transport() {
        use std::io::BufRead;
        let (temp, mut store) = fixture();
        if std::env::var_os("ATHENA_ENGINEERING_RENDERER_TEST").is_none() {
            assert!(EngineeringV2Service::new(&store)
                .receipts(PROJECT)
                .unwrap()
                .is_empty());
            return;
        }
        println!("ENGINEERING {}", json!({"ready":true}));
        for line in std::io::stdin().lock().lines() {
            let msg: serde_json::Value = serde_json::from_str(&line.unwrap()).unwrap();
            let a = &msg["args"];
            let p = a["projectId"].as_str().unwrap();
            if msg["command"] == "restart" {
                drop(store);
                store = super::super::open_test_store(temp.path());
                println!("ENGINEERING {}", json!({"id": msg["id"], "value":true}));
                continue;
            }
            let result: Result<serde_json::Value> = async {
                let service = EngineeringV2Service::new(&store);
                let request = || {
                    serde_json::from_value::<ResearchObjective>(a["objective"].clone())
                        .map_err(|_| EngineError::new("engineering_input", "Invalid objective."))
                };
                Ok(match msg["command"].as_str().unwrap() {
                    "select_project" => json!(store.select_project(p)?),
                    "engineering_v2_plan" => json!(service.plan(p, &request()?).await?),
                    "engineering_v2_capabilities" => json!(service.capabilities(p).await?),
                    "engineering_v2_receipts" => json!(service.receipts(p)?),
                    "engineering_v2_execute" => {
                        let plan = service.plan(p, &request()?).await?;
                        json!(
                            service
                                .execute(
                                    p,
                                    &plan,
                                    a["approvedSha256"].as_str(),
                                    |_| async {
                                        if msg["operatorApproved"] == true {
                                            Ok(())
                                        } else {
                                            Err(EngineError::new(
                                                "approval_declined",
                                                "Operator declined.",
                                            ))
                                        }
                                    },
                                    &CancellationToken::new()
                                )
                                .await?
                        )
                    }
                    _ => panic!("Unknown test command"),
                })
            }
            .await;
            let reply = match result {
                Ok(value) => json!({"id":msg["id"], "value":value}),
                Err(error) => json!({"id":msg["id"], "error":error}),
            };
            println!("ENGINEERING {reply}");
        }
    }
}
