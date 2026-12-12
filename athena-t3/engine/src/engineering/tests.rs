use super::*;
use std::sync::Mutex;
use tempfile::TempDir;

const PROJECT: &str = "project";
const SESSION: &str = "thread";

fn workspace() -> (TempDir, DesktopStore) {
    let root = tempfile::tempdir().unwrap();
    let store = DesktopStore::open(&root.path().join("lab/native.db"), None).unwrap();
    store
        .create_project_with_setup(PROJECT, PROJECT, None, Some((SESSION, SESSION)))
        .unwrap();
    (root, store)
}

fn box_request() -> Value {
    json!({"pluginId":"python_cad","toolId":"box","parameters":{"lengthMm":30,"widthMm":50,"heightMm":23}})
}

struct Broker {
    decision: Decision,
    prompts: Mutex<Vec<ApprovalRequest>>,
}

impl Broker {
    fn new(decision: Decision) -> Arc<Self> {
        Arc::new(Self {
            decision,
            prompts: Mutex::default(),
        })
    }
}

impl ApprovalBroker for Broker {
    fn decide<'a>(&'a self, request: &'a ApprovalRequest) -> ApprovalFuture<'a> {
        self.prompts.lock().unwrap().push(request.clone());
        Box::pin(async { Ok(self.decision) })
    }
}

#[tokio::test]
async fn typed_catalog_and_exact_approval_protect_the_local_process() {
    if !python_cad::available() {
        return;
    }
    let (_root, store) = workspace();
    let tools = catalog(&store, PROJECT).unwrap();
    let cad = tools["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["pluginId"] == "python_cad")
        .unwrap();
    assert_eq!(cad["toolId"], "box");
    assert_eq!(cad["parameters"]["additionalProperties"], false);
    let request = box_request();
    let cancel = CancellationToken::new();
    let broker = Broker::new(Decision::Deny);
    let err = execute(
        &store,
        PROJECT,
        SESSION,
        request.clone(),
        broker.clone(),
        &cancel,
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "approval_declined");
    let prompts = broker.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 1);
    let prompt = &prompts[0];
    assert_eq!(prompt.project, PROJECT);
    assert_eq!(prompt.session, SESSION);
    assert_eq!(prompt.tool, python_cad::NAME);
    assert_eq!(prompt.arguments, request["parameters"]);
    assert_eq!(prompt.subject["program"], "/usr/bin/python3");
    assert!(store.publication(PROJECT, "box.stl", 1).is_err());
}

#[tokio::test]
async fn cancellation_wins_over_a_late_approval_and_releases_the_session() {
    if !python_cad::available() {
        return;
    }
    struct LateApproval(CancellationToken);
    impl ApprovalBroker for LateApproval {
        fn decide<'a>(&'a self, _: &'a ApprovalRequest) -> ApprovalFuture<'a> {
            Box::pin(async {
                self.0.cancel();
                Ok(Decision::Approve)
            })
        }
    }
    let (_root, store) = workspace();
    let cancel = CancellationToken::new();
    let err = execute(
        &store,
        PROJECT,
        SESSION,
        box_request(),
        Arc::new(LateApproval(cancel.clone())),
        &cancel,
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "cancelled");
    let next = execute(
        &store,
        PROJECT,
        SESSION,
        box_request(),
        Broker::new(Decision::Deny),
        &CancellationToken::new(),
    )
    .await
    .unwrap_err();
    assert_eq!(next.code, "approval_declined");
    assert!(store.publication(PROJECT, "box.stl", 1).is_err());
}

#[tokio::test]
async fn rejects_paths_commands_bad_dimensions_and_model_grants() {
    let (_root, store) = workspace();
    let broker = Broker::new(Decision::Approve);
    let mut bad = Vec::new();
    for (key, value) in [
        ("path", json!("/tmp/example")),
        ("command", json!("invalid")),
        ("widthMm", json!(0)),
        ("lengthMm", json!(1001)),
        ("heightMm", json!("abc")),
    ] {
        let mut request = box_request();
        request["parameters"][key] = value;
        bad.push(request);
    }
    let mut self_approval = box_request();
    self_approval["approve"] = json!(true);
    bad.push(self_approval);
    bad.push(json!({"pluginId":"unregistered","toolId":"box","parameters":{}}));
    bad.push(json!({"pluginId":"cadquery","toolId":"drilled_block","parameters":{}}));
    for request in bad {
        assert!(execute(
            &store,
            PROJECT,
            SESSION,
            request,
            broker.clone(),
            &CancellationToken::new()
        )
        .await
        .is_err());
    }
    assert!(broker.prompts.lock().unwrap().is_empty());
    assert!(store.publication(PROJECT, "box.stl", 1).is_err());
}

#[tokio::test]
async fn disabled_project_plugin_cannot_use_a_system_fallback() {
    let (_root, store) = workspace();
    let plugin = sdk::inspect(&store, PROJECT, "ngspice").unwrap();
    sdk::configure(&store, PROJECT, &plugin.manifest.plugin, 0, false).unwrap();
    let catalog = catalog(&store, PROJECT).unwrap();
    assert!(!catalog["tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|tool| tool["pluginId"] == "ngspice"));
    let broker = Broker::new(Decision::Deny);
    for (tool, parameters) in [
        (
            "rc_analysis",
            json!({"resistanceOhms":1000,"capacitanceFarads":1e-6}),
        ),
        (
            ngspice::NAME,
            json!({"resistance_ohms":1000,"capacitance_farads":1e-6}),
        ),
    ] {
        let request = json!({"pluginId":"ngspice","toolId":tool,"parameters":parameters});
        let err = execute(
            &store,
            PROJECT,
            SESSION,
            request,
            broker.clone(),
            &CancellationToken::new(),
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "engineering_unavailable");
    }
    assert!(broker.prompts.lock().unwrap().is_empty());
}

#[tokio::test]
async fn approved_python_cad_publishes_verifiable_same_run_editions() {
    if !python_cad::available() {
        return;
    }
    let (_root, store) = workspace();
    let broker = Broker::new(Decision::Approve);
    let output = execute(
        &store,
        PROJECT,
        SESSION,
        box_request(),
        broker.clone(),
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(output["data"]["volumeMm3"], 34500.);
    assert_eq!(output["data"]["surfaceAreaMm2"], 6680.);
    let artifacts = output["artifacts"].as_array().unwrap();
    assert_eq!(artifacts.len(), 2);
    let (mesh, bytes) = store.publication(PROJECT, "box.stl", 1).unwrap();
    let (report, json) = store
        .publication(PROJECT, "box_measurements.json", 1)
        .unwrap();
    assert_eq!(artifacts[0], json!(mesh));
    assert_eq!(artifacts[1], json!(report));
    assert_eq!(mesh.run, report.run);
    assert_eq!(mesh.session.as_deref(), Some(SESSION));
    assert_eq!(
        mesh.run,
        Some(broker.prompts.lock().unwrap()[0].run.clone())
    );
    assert_eq!(bytes.len(), 684);
    let data: Value = serde_json::from_slice(&json).unwrap();
    assert_eq!(data["execution"]["stdout_sha256"], mesh.sha256);
    assert_eq!(data["verified"], true);
    assert!(python_cad::measure(&bytes, [30., 50., 24.]).is_err());
    // Replacing the second bottom triangle with the first would preserve
    // both signed volume and area, but leaves the shell open.
    let mut open = bytes.to_vec();
    open.copy_within(84..134, 134);
    assert!(python_cad::measure(&open, [30., 50., 23.]).is_err());
}
