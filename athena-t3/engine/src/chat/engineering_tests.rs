use super::*;

const THREAD: &str = "design-notes";
const OTHER: &str = "unrelated";

async fn invoke(dir: &Path, thread: &str, action: &str, input: &Value, approval: &str) -> Value {
    let body = json!({"thread": thread, "action": action, "input": input});
    handle(dir.into(), body.to_string(), approval.into()).await
}

fn read_output(dir: &Path, receipt: &Value) -> Vec<u8> {
    let name = receipt["name"].as_str().unwrap();
    let version = receipt["version"].as_u64().unwrap();
    let item = outputs(dir, THREAD, Some((name, version))).unwrap();
    let data = STANDARD.decode(item["data"].as_str().unwrap()).unwrap();
    assert_eq!(format!("{:x}", Sha256::digest(&data)), receipt["sha256"]);
    data
}

#[tokio::test]
async fn chat_catalog_to_approved_cad_and_thread_scoped_outputs() {
    let profile = tempfile::tempdir().unwrap();
    let dir = profile.path();
    let catalog = invoke(dir, THREAD, "catalog", &json!({}), "").await;
    let tool = catalog["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["pluginId"] == "python_cad" && tool["toolId"] == "box");
    let Some(tool) = tool else {
        assert!(catalog["unavailable"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["pluginId"] == "python_cad" && p["state"] == "not_installed"));
        return;
    };
    let parameters = json!({"lengthMm": 11, "widthMm": 23, "heightMm": 37});
    let request = json!({
        "pluginId": tool["pluginId"], "toolId": tool["toolId"], "parameters": parameters,
    });
    let preview = invoke(dir, THREAD, "engineering", &request, "").await;
    let prompt = preview["approval"]["message"].as_str().unwrap();
    assert!(prompt.contains("python_cad") && prompt.contains("box"));
    assert!(prompt.contains(&parameters.to_string()));
    let digest = preview["approval"]["digest"].as_str().unwrap();
    assert_eq!(digest.len(), 64);
    let mut changed = request.clone();
    changed["parameters"]["lengthMm"] = json!(12);
    for (thread, input) in [(THREAD, &changed), (OTHER, &request)] {
        let rejected = invoke(dir, thread, "engineering", input, digest).await;
        assert_eq!(rejected["code"], "research_input");
        assert_eq!(outputs(dir, thread, None).unwrap()["outputs"], json!([]));
    }
    let completed = invoke(dir, THREAD, "engineering", &request, digest).await;
    assert_eq!(completed["status"], "completed", "{completed}");
    assert!(completed.get("approval").is_none());
    assert_eq!(completed["data"]["volumeMm3"], 9361.);
    assert_eq!(completed["data"]["verified"], true);
    let saved = &completed["saved"];
    assert_eq!(saved, &completed["artifacts"]);
    assert_eq!(saved.as_array().unwrap().len(), 2);
    assert_eq!(saved[0]["name"], "box.stl");
    assert_eq!(saved[1]["name"], "box_measurements.json");
    let mesh = read_output(dir, &saved[0]);
    assert_eq!(mesh.len(), 84 + 50 * 12);
    let report: Value = serde_json::from_slice(&read_output(dir, &saved[1])).unwrap();
    assert_eq!(report["verification"]["watertight"], true);
    assert_eq!(report["verification"]["sha256"], saved[0]["sha256"]);
    assert!(outputs(dir, OTHER, Some(("box.stl", 1))).is_err());
    assert!(outputs(dir, THREAD, Some((LEDGER, 1))).is_err());

    // The checkpoint advanced. The same approval must not create another edition.
    let replay = invoke(dir, THREAD, "engineering", &request, digest).await;
    assert_eq!(replay["code"], "research_input");
    assert_eq!(&outputs(dir, THREAD, None).unwrap()["outputs"], saved);
    // A later "write it up" should retain the actual measurement and budget.
    let continued = invoke(dir, THREAD, "resume", &json!({}), "").await;
    assert_eq!(continued["status"], "running");
    assert_eq!(continued["measurements"][0]["volumeMm3"], 9361.);
    assert_eq!(continued["experiments"], 1);
    assert_eq!(continued["outputs"], *saved);
}

#[tokio::test]
async fn step_selection_requires_an_exact_edition_and_matching_adapter() {
    use crate::host::{AttachmentType, ResearchSession};
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let session = ResearchSession::new(dir, THREAD).unwrap();
    let raw = include_bytes!(
        "../../../../docs/native-engine/evidence/research-tool-execution/cad/AthenaModel.step"
    );
    let sha = format!("{:x}", Sha256::digest(raw));
    assert!(session
        .attach(AttachmentType::Step, raw[..128].to_vec(), sha.clone())
        .await
        .is_err());
    let item = session
        .attach(AttachmentType::Step, raw.to_vec(), sha.clone())
        .await
        .unwrap();
    let input = json!({"source":{"mediaType":"model/step","version":item.version,"sha256":sha}});
    let selected: Selection = read(&input["source"]).unwrap();
    let store = open(&path(dir, THREAD)).unwrap();
    assert_eq!(selected.receipt(&store, PROJECT, SESSION).unwrap(), item);
    assert_eq!(selected.pin().name, item.name);
    assert!(selected
        .receipt(&open(&path(dir, OTHER)).unwrap(), PROJECT, SESSION)
        .is_err());
    assert!(invoke(dir, THREAD, "analyze_csv", &input, "").await["error"].is_string());
    assert!(session.outputs().await.unwrap().outputs.is_empty());
    assert!(outputs(dir, THREAD, Some((&item.name, item.version))).is_err());
    let plugins = invoke(dir, THREAD, "catalog", &json!({}), "").await;
    let mesh = plugins["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["pluginId"] == "gmsh-scipy")
        .unwrap();
    assert!(mesh["availableAfterSetup"]
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t["toolId"] == "mesh_step" && t["sourceType"] == "model/step"));
    let request = json!({"pluginId":"gmsh-scipy","operation":"install"});
    let pending = invoke(dir, THREAD, "plugin", &request, "").await;
    if mesh["operation"] == "install" {
        assert!(pending["approval"]["message"]
            .as_str()
            .unwrap()
            .contains("SHA-256"));
        let digest = pending["approval"]["digest"].as_str().unwrap();
        assert!(invoke(dir, OTHER, "plugin", &request, digest).await["error"].is_string());
        assert!(invoke(
            dir,
            THREAD,
            "plugin",
            &json!({"pluginId":"gmsh-scipy","operation":"enable"}),
            digest
        )
        .await["error"]
            .is_string());
    } else {
        assert!(pending["error"].is_string());
    }
    assert!(invoke(
        dir,
        THREAD,
        "plugin",
        &json!({"pluginId":"gmsh-scipy","operation":"install","path":"ignored"}),
        ""
    )
    .await["error"]
        .is_string());
    assert_eq!(
        plugins,
        invoke(dir, THREAD, "catalog", &json!({}), "").await
    );
}

// Opt-in smoke tests run the supported local applications in a temporary study.
// They never install packages or alter a real workspace.
async fn installed_tool(
    plugin: &str,
    tool: &str,
    parameters: Value,
    expected: &[&str],
    summary: &str,
) {
    use crate::host::{Action, ResearchSession, Response, ToolCall};
    let profile = tempfile::tempdir().unwrap();
    let session = ResearchSession::new(profile.path(), THREAD).unwrap();
    let Response::Result(catalog) = session
        .request(ToolCall {
            action: Action::Catalog,
            input: json!({}),
        })
        .await
        .unwrap()
    else {
        panic!("unexpected approval")
    };
    assert!(
        catalog["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["pluginId"] == plugin && entry["toolId"] == tool),
        "{plugin} is not installed or supported"
    );
    let call = ToolCall {
        action: Action::Engineering,
        input: json!({"pluginId":plugin,"toolId":tool,"parameters":parameters}),
    };
    let Response::Approval(approval) = session.request(call).await.unwrap() else {
        panic!("missing approval")
    };
    assert!(approval.message.contains(plugin));
    assert!(session.outputs().await.unwrap().outputs.is_empty());
    let result = approval.accept().await.unwrap();
    assert_eq!(result["status"], "completed");
    let reopened = ResearchSession::new(profile.path(), THREAD).unwrap();
    let index = reopened.outputs().await.unwrap();
    let finding = &index.study.as_ref().unwrap().findings[0];
    assert!(finding.summary.contains(summary), "{}", finding.summary);
    for name in expected {
        let receipt = index.outputs.iter().find(|r| r.name == *name).unwrap();
        let file = reopened.open(receipt).await.unwrap();
        assert!(!file.bytes.is_empty());
        assert_eq!(format!("{:x}", Sha256::digest(&file.bytes)), receipt.sha256);
    }
    println!(
        "{} · {} verified outputs",
        finding.summary,
        index.outputs.len()
    );
}

#[tokio::test]
#[ignore = "requires a local FreeCAD installation"]
async fn local_application_freecad() {
    installed_tool(
        "freecad",
        "freecad_create_bracket",
        json!({"widthMm":48,"baseDepthMm":30,"wallHeightMm":22,"thicknessMm":4,"holeDiameterMm":4}),
        &[
            "AthenaModel.step",
            "AthenaModel.FCStd",
            "AthenaModel-verification.json",
        ],
        "48",
    )
    .await;
}

#[tokio::test]
#[ignore = "requires a local ngspice installation"]
async fn local_application_ngspice() {
    installed_tool(
        "ngspice",
        "ngspice_rc_analysis",
        json!({"resistance_ohms":1000,"capacitance_farads":1e-6}),
        &["rc_simulation.json", "rc_response.svg", "rc_sweep.csv"],
        "159.",
    )
    .await;
}
