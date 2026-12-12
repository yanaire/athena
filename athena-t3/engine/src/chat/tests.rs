use super::*;

const THREAD: &str = "athena-test";

async fn call(dir: &Path, action: &str, input: Value, approval: &str) -> Value {
    let body = json!({"thread":THREAD,"action":action,"input":input});
    handle(dir.into(), body.to_string(), approval.into()).await
}
async fn control(dir: &Path, action: &str) -> Value {
    call(dir, action, json!({}), "").await
}
async fn begin(dir: &Path, goal: &str) {
    let result = call(dir, "begin", json!({"goal":goal}), "").await;
    assert_eq!(result["status"], "running", "{result}");
}

#[tokio::test]
async fn pause_resume_recovery_and_output_route_are_bounded() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    begin(dir, "Study a passband").await;
    let plan = json!({"targetHz":1000});
    let challenge = call(dir, "rc", plan.clone(), "").await;
    let old = challenge["approval"]["digest"].as_str().unwrap();
    assert_eq!(control(dir, "pause").await["status"], "paused");
    assert!(call(dir, "rc", plan.clone(), old).await["error"].is_string());
    assert_eq!(control(dir, "resume").await["status"], "running");
    assert!(call(dir, "rc", plan.clone(), old).await["error"].is_string());

    // Simulate process termination between dispatch and confirmation.
    let store = open(&path(dir, THREAD)).unwrap();
    let (mut saved, version) = Checkpoint::load(&store).unwrap();
    saved.pending = Some("rc".into());
    saved.experiments = 1;
    saved.save(&store, version).unwrap();
    drop(store);
    let interrupted = control(dir, "status").await;
    assert_eq!(interrupted["pending"], "rc", "{interrupted}");
    assert!(call(dir, "rc", plan.clone(), "").await["error"].is_string());
    let recovery = control(dir, "resume").await;
    let digest = recovery["approval"]["digest"].as_str().unwrap();
    assert_eq!(
        call(dir, "resume", json!({}), digest).await["experiments"],
        1
    );
    let challenge = call(dir, "rc", plan.clone(), "").await;
    let approved = call(
        dir,
        "rc",
        plan,
        challenge["approval"]["digest"].as_str().unwrap(),
    )
    .await;
    assert_eq!(approved["measurements"]["verified"], true, "{approved}");
    let result = control(dir, "status").await;
    assert_eq!(result["experiments"], 2);
    assert_eq!(result["measurements"][0]["targetHz"], 1000.);
    assert_eq!(control(dir, "cancel").await["status"], "cancelled");
    begin(dir, "A new topic").await;
    assert_eq!(control(dir, "status").await["outputs"], json!([]));
    let read = |action: &str| {
        crate::execute(
            dir.display().to_string(),
            json!({"thread":THREAD,"action":action}).to_string(),
        )
    };
    assert!(read("cancel").await["error"].is_string());
    assert_eq!(read("outputs").await["outputs"], approved["saved"]);
    assert_eq!(control(dir, "status").await["status"], "running");
}

#[tokio::test]
async fn preregistered_pair_retries_once_and_keeps_the_first_failure() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    begin(dir, "Check the grouped signal hypothesis").await;
    let input = json!({"dataset":"signal","minimum":0.5,"seed":42});
    let challenge = call(dir, "compare", input.clone(), "").await;
    let digest = challenge["approval"]["digest"].as_str().unwrap();
    let changed = json!({"dataset":"signal","minimum":0.01,"seed":42});
    assert!(call(dir, "compare", changed, digest).await["error"].is_string());
    let result = call(dir, "compare", input.clone(), digest).await;
    assert_eq!(
        result["trials"][0]["verification"]["supported"], false,
        "{result}"
    );
    assert_eq!(result["trials"][0]["seed"], 42);
    assert_eq!(result["trials"][1]["seed"], 43);
    for trial in result["trials"].as_array().unwrap() {
        assert_eq!(trial["protocol"]["minimum_improvement"], 0.5);
        assert_eq!(trial["verification"]["reproduced"], true);
    }
    assert_eq!(control(dir, "status").await["experiments"], 4);
    assert!(call(dir, "compare", input, "").await["error"].is_string());
    assert_eq!(result["saved"].as_array().unwrap().len(), 13);
    assert_eq!(result["saved"][0]["name"], "trial-1-protocol.json");
    assert_eq!(result["saved"][6]["name"], "trial-2-protocol.json");
    let after = control(dir, "status").await;
    assert_eq!(after["measurements"], result["trials"]);
}

fn manuscript(prose: &str) -> Value {
    let neutral =
        "이 글에서는 확보한 기록을 바탕으로 적용 범위와 추가 검토가 필요한 한계를 정리합니다.";
    json!({"title":"합성 신호 결과 검토","abstract":neutral,"introduction":neutral,"related_work":neutral,
        "methods":neutral,"results_analysis":prose,"discussion":neutral,"limitations":neutral,"conclusion":neutral})
}

#[tokio::test]
async fn incomplete_experiments_and_unsupported_claims_stay_drafts_across_restarts() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    begin(
        dir,
        "합성 신호의 균형 정확도를 확인하고 근거와 함께 보고해 줘",
    )
    .await;
    let clean=manuscript("합성 신호 실험의 전체 성능은 기록된 표에서 확인할 수 있으며 실제 신호로 확대해 해석할 수 없습니다.");
    {
        // The kernel failed after registration, before the first measurement.
        let store = open(&path(dir, THREAD)).unwrap();
        let (mut state, v) = Checkpoint::load(&store).unwrap();
        let protocol = Comparison {
            dataset: Dataset::Signal,
            seed: 42,
            minimum: 0.1,
        }
        .freeze()
        .unwrap();
        state.outputs.push(
            publish(
                &store,
                "trial-1-protocol.json",
                "application/json",
                &bytes(&protocol).unwrap(),
            )
            .unwrap(),
        );
        state.experiments = 2;
        state.save(&store, v).unwrap();
    }
    let first = call(dir, "report", clean.clone(), "").await;
    assert_eq!(first["status"], "needs_revision", "{first}");
    assert_eq!(first["saved"][0]["name"], manuscript::DRAFT);
    assert_eq!(control(dir, "status").await["status"], "needs_revision");
    let input = json!({"dataset":"signal","seed":42,"minimum":0.1});
    let prompt = call(dir, "compare", input.clone(), "").await;
    let executed = call(
        dir,
        "compare",
        input,
        prompt["approval"]["digest"].as_str().unwrap(),
    )
    .await;
    assert_eq!(
        executed["trials"][0]["verification"]["reproduced"], true,
        "{executed}"
    );
    for text in [
        "The proposed classifier recorded a balanced accuracy of 99.99%, improving on the baseline by 75 percentage points.",
        "제안한 분류기가 정확도를 75%p나 높였다는 실험 결과를 이번 시험에서 확인했습니다.",
        "실제 측정을 종합하면 제안한 방법의 균형 정확도는 0.9999에 이릅니다.",
    ] {
        let blocked=call(dir,"report",manuscript(text),"").await;
        assert_eq!(blocked["status"],"needs_revision","{blocked}");
        assert!(blocked["reason"].as_str().unwrap().contains("결과 해석"));
        assert!(outputs(dir,THREAD,Some(("manuscript.md",1))).is_err());
        assert!(outputs(dir,THREAD,Some(("project.athena",1))).is_err());
    }
    let unknown =
        manuscript("시험 결과는 {{trial-9.result}}이며 전체 모집단으로 일반화할 수 없습니다.");
    let bad = call(dir, "report", unknown, "").await;
    assert_eq!(bad["status"], "needs_revision");
    let bound = executed["trials"][0]["inlineResult"].as_str().unwrap();
    // The failed protocol is still trial-1. Never silently cite it.
    assert_eq!(bound, "{{trial-2.result}}");
    let corrected = manuscript(&format!(
        "{bound}로 나타났으며 실제 신호의 성능을 보장할 수 없습니다."
    ));
    let final_result = call(dir, "report", corrected, "").await;
    assert_eq!(final_result["status"], "completed", "{final_result}");
    let store = open(&path(dir, THREAD)).unwrap();
    let md = String::from_utf8(store.publication(PROJECT, "manuscript.md", 1).unwrap().1).unwrap();
    assert!(md.contains("+12.50 pp"));
    assert!(md.contains("trial-2 · 합성 데이터 · 균형 정확도 61.90% → 74.40% (+12.50 %p)"));
    assert!(!md.contains("{{trial"));
    assert!(!md.contains(manuscript::DRAFT) && !md.contains("99.99%"));
}

#[tokio::test]
async fn approved_extension_retains_evidence_and_cannot_repeat_an_interrupted_step() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    begin(dir, "필터").await;
    {
        let store = open(&path(dir, THREAD)).unwrap();
        let (mut state, v) = Checkpoint::load(&store).unwrap();
        state.started = now() - 86_400;
        state.save(&store, v).unwrap();
    }
    assert_eq!(control(dir, "status").await["remainingSeconds"], 900);
    let spec = json!({"targetHz":1000});
    let preview = call(dir, "rc", spec.clone(), "").await;
    let result = call(
        dir,
        "rc",
        spec,
        preview["approval"]["digest"].as_str().unwrap(),
    )
    .await;
    {
        let store = open(&path(dir, THREAD)).unwrap();
        let (mut state, v) = Checkpoint::load(&store).unwrap();
        state.pending = Some("engineering".into());
        state.active_ms = Some(900_000);
        state.save(&store, v).unwrap();
    }
    let expired = control(dir, "status").await;
    assert_eq!(expired["status"], "expired");
    let recovery = control(dir, "resume").await;
    let prompt = recovery["approval"]["message"].as_str().unwrap();
    assert!(prompt.contains("engineering") && prompt.contains("15분"));
    let recovered = call(
        dir,
        "resume",
        json!({}),
        recovery["approval"]["digest"].as_str().unwrap(),
    )
    .await;
    assert_eq!(recovered["remainingSeconds"], 900);
    assert_eq!(recovered["outputs"], result["saved"]);
    assert_eq!(recovered["experiments"], 1);
    assert!(recovered["pending"].is_null());
}

#[tokio::test]
async fn invalid_dimensions_never_request_approval_or_consume_budget() {
    let dir = tempfile::tempdir().unwrap();
    begin(dir.path(), "CAD").await;
    let invalid=call(dir.path(),"engineering",json!({"pluginId":"python_cad","toolId":"box","parameters":{"lengthMm":0,"widthMm":20,"heightMm":10}}),"").await;
    assert!(invalid["error"].is_string() && invalid.get("approval").is_none());
    assert_eq!(control(dir.path(), "status").await["experiments"], 0);
}

#[tokio::test]
async fn status_is_read_only_even_while_work_is_active() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let ledger = path(dir, THREAD);
    assert_eq!(control(dir, "status").await["status"], "idle");
    assert!(!ledger.exists());
    begin(dir, "Check active work").await;
    let token = CancellationToken::new();
    RUNNING
        .lock()
        .unwrap()
        .insert(ledger.clone(), ActiveStep::new(token.clone()));
    let _lease = Lease(ledger);
    assert_eq!(control(dir, "status").await["status"], "running");
    assert!(!token.is_cancelled());
    assert!(control(dir, "pause").await["error"].is_string());
    assert_eq!(control(dir, "cancel").await["status"], "cancelling");
    assert!(token.is_cancelled());
}

#[tokio::test]
async fn a_stopped_turn_preserves_an_unconfirmed_step_until_review() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    begin(dir, "Resume after interrupt").await;
    let ledger = path(dir, THREAD);
    let store = open(&ledger).unwrap();
    let (mut state, version) = Checkpoint::load(&store).unwrap();
    let token = CancellationToken::new();
    RUNNING
        .lock()
        .unwrap()
        .insert(ledger.clone(), ActiveStep::new(token.clone()));
    let lease = Lease(ledger.clone());
    state.pending = Some("engineering".into());
    state.experiments = 1;
    interrupt(dir, THREAD);
    assert!(token.is_cancelled());
    let abandon = RUNNING.lock().unwrap()[&ledger].abandon;
    assert!(!abandon);
    state.stopped(abandon, false, false);
    state.save(&store, version).unwrap();
    drop(lease);
    let saved = control(dir, "status").await;
    assert_eq!(saved["status"], "paused");
    assert_eq!(saved["pending"], "engineering");
    assert!(
        call(dir, "begin", json!({"goal":"discard previous study"}), "").await["error"].is_string()
    );
    let decision = control(dir, "resume").await;
    let result = call(
        dir,
        "resume",
        json!({}),
        decision["approval"]["digest"].as_str().unwrap(),
    )
    .await;
    assert_eq!(result["status"], "running");
    assert!(result["pending"].is_null());
    assert_eq!(result["experiments"], 1);
    assert_eq!(control(dir, "cancel").await["status"], "cancelled");
}
