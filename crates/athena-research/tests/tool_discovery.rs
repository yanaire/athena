use athena_core::ToolDefinition;
use athena_research::autonomous::tool_discovery::{
    registered_tools, ResearchToolCatalog, ToolAvailability, ToolCategory, ToolSearchQuery,
};
use athena_runtime::{
    chat_tools::{
        approval::{ApprovalBroker, ApprovalFuture, ApprovalRequest, Decision},
        dispatch::{execute, Invocation},
        ngspice, Access, Call, Capabilities, Scope, Tool,
    },
    CancellationToken,
};
use athena_storage::DesktopStore;
use athena_tooling::{code_mode, plugins::sdk::PluginManifest};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::Instant;

fn project() -> (tempfile::TempDir, DesktopStore) {
    let dir = tempfile::tempdir().unwrap();
    let store = DesktopStore::open(&dir.path().join("private/native.db"), None).unwrap();
    store.create_project("study", "Study").unwrap();
    store.create_session("study", "work", "Work").unwrap();
    (dir, store)
}

fn access<'a>(store: &'a DesktopStore, tools: &'a [Box<dyn Tool>]) -> Access<'a> {
    Access {
        store,
        project: "study",
        tools,
    }
}

#[test]
fn compact_search_and_goal_recommendations_defer_the_schema() {
    let (_dir, store) = project();
    let catalog = ResearchToolCatalog::new(access(&store, &[]), "work", &[], None).unwrap();
    let goals = catalog.recommend_for_goal("Measure the cutoff and step response of an RC filter");
    assert!(goals
        .iter()
        .any(|s| s.name == ngspice::NAME && s.category == ToolCategory::CircuitSimulation));
    let signal = catalog.recommend_for_goal("Compare the RMS of EMG signals");
    for category in [ToolCategory::SignalAnalysis, ToolCategory::PythonNotebook] {
        assert!(signal.iter().any(|s| s.category == category));
    }
    let mut query = ToolSearchQuery {
        keyword: Some("ngspice".into()),
        category: Some(ToolCategory::CircuitSimulation),
        ..Default::default()
    };
    let results = catalog.search(&query);
    let summary = results.iter().find(|s| s.name == ngspice::NAME).unwrap();
    assert!(
        matches!(&summary.availability, ToolAvailability::Unavailable {reason} if !reason.is_empty())
    );
    assert!(!catalog.is_executable(ngspice::NAME));
    let compact = serde_json::to_value(summary).unwrap();
    assert_eq!(compact.as_object().unwrap().len(), 8);
    for field in ["definition", "parameters", "properties", "resistance_ohms"] {
        assert!(!compact.to_string().contains(field));
    }
    let schema = &catalog
        .inspect(ngspice::NAME)
        .unwrap()
        .definition
        .parameters;
    assert_eq!(schema, &ngspice::definition().parameters);
    assert_eq!(schema["properties"]["resistance_ohms"]["type"], "number");
    assert!(catalog.inspect("unregistered_tool").is_err());
    query.only_available = true;
    assert!(catalog.search(&query).is_empty());
    assert!(ResearchToolCatalog::new(access(&store, &[]), "foreign", &[], None).is_err());
}

#[test]
fn manifests_code_contracts_and_remote_status_convey_no_execution_grant() {
    let (_dir, store) = project();
    let mut manifest: PluginManifest = serde_json::from_str(include_str!(
        "../../../examples/plugins/rc-circuit-analyzer/plugin.json"
    ))
    .unwrap();
    manifest.supported_platforms = vec![std::env::consts::OS.into()];
    let catalog = ResearchToolCatalog::new(
        access(&store, &[]),
        "work",
        std::slice::from_ref(&manifest),
        Some(ToolAvailability::Available),
    )
    .unwrap();
    let plugin = catalog.inspect("rc-circuit-analyzer:analyze").unwrap();
    assert_eq!(plugin.summary.category, ToolCategory::InstalledPlugin);
    assert!(matches!(
        plugin.summary.availability,
        ToolAvailability::RequiresProjectGrant { .. }
    ));
    assert_eq!(plugin.definition.parameters, manifest.tools[0].input_schema);
    assert!(!plugin.project_permissions.is_empty());
    assert!(!catalog.is_executable(&plugin.summary.name));
    for contract in code_mode::catalog() {
        let id = contract["id"].as_str().unwrap();
        let record = catalog.inspect(id).unwrap();
        assert_eq!(
            record.code_mode_contract_hash.as_deref(),
            contract["hash"].as_str()
        );
        assert_eq!(record.definition.parameters, contract["inputSchema"]);
        assert!(!catalog.is_executable(id));
    }
    assert!(!catalog.is_executable("remote_compute"));
    assert!(matches!(
        catalog
            .inspect("remote_compute")
            .unwrap()
            .summary
            .availability,
        ToolAvailability::Unavailable { .. }
    ));
    assert!(!catalog.is_executable("shell"));
}

#[test]
fn scoped_bindings_keep_their_schema_during_discovery() {
    struct Bound(ToolDefinition);
    impl Tool for Bound {
        fn definition(&self) -> ToolDefinition {
            self.0.clone()
        }
        fn call<'a>(&'a self, _: &'a Value, _: Scope<'a>) -> Call<'a> {
            panic!("Discovery must not invoke a tool")
        }
    }
    let (_dir, store) = project();
    let binding = |name: &str, parameters| -> Box<dyn Tool> {
        Box::new(Bound(ToolDefinition {
            name: name.into(),
            description: "Scoped host adapter".into(),
            parameters,
        }))
    };
    let contracts = code_mode::catalog();
    let csv = contracts
        .iter()
        .find(|c| c["id"] == code_mode::CSV)
        .unwrap();
    let mut tools = vec![
        binding(code_mode::CSV, csv["inputSchema"].clone()),
        binding(
            "remote_compute",
            json!({"type":"object", "required":["jobId"]}),
        ),
        binding(
            "mcp_1_neuro_index",
            json!({"type":"object", "required":["query"]}),
        ),
    ];
    let catalog = ResearchToolCatalog::new(access(&store, &tools), "work", &[], None).unwrap();
    for (name, category) in [
        (code_mode::CSV, ToolCategory::CsvAnalysis),
        ("remote_compute", ToolCategory::RemoteCompute),
        ("mcp_1_neuro_index", ToolCategory::RegisteredMcp),
    ] {
        let record = catalog.inspect(name).unwrap();
        assert_eq!(record.summary.category, category);
        assert_eq!(record.summary.availability, ToolAvailability::Available);
        assert!(catalog.is_executable(name));
    }
    assert_eq!(
        catalog
            .inspect(code_mode::CSV)
            .unwrap()
            .code_mode_contract_hash
            .as_deref(),
        csv["hash"].as_str()
    );
    assert_eq!(
        catalog
            .inspect("remote_compute")
            .unwrap()
            .definition
            .parameters,
        tools[1].definition().parameters
    );
    tools[0] = binding(code_mode::CSV, json!({"type":"object"}));
    assert!(ResearchToolCatalog::new(access(&store, &tools), "work", &[], None).is_err());
}

struct Broker {
    decision: Decision,
    requests: Mutex<Vec<ApprovalRequest>>,
}

impl ApprovalBroker for Broker {
    fn decide<'a>(&'a self, request: &'a ApprovalRequest) -> ApprovalFuture<'a> {
        self.requests.lock().unwrap().push(request.clone());
        Box::pin(async move { Ok(self.decision) })
    }
}

#[tokio::test]
async fn real_ngspice_approval_and_published_editions() {
    let installation = athena_tooling::engineering_rc::ngspice_available();
    if cfg!(target_os = "macos") && std::path::Path::new("/opt/homebrew/bin/ngspice").exists() {
        assert!(installation, "Homebrew ngspice must be discoverable");
    }
    if !installation {
        eprintln!("Skipping the real process check: ngspice is unavailable");
        return;
    }
    let (_dir, store) = project();
    let args = json!({"resistance_ohms": 1000, "capacitance_farads": 1e-6});
    for (run, decision) in [("denied", Decision::Deny), ("approved", Decision::Approve)] {
        let broker = Arc::new(Broker {
            decision,
            requests: Mutex::default(),
        });
        let tools = registered_tools(
            &store,
            "study",
            "work",
            Capabilities {
                attachment: None,
                approval: broker.clone(),
                browser: None,
                freecad: false,
            },
        )
        .unwrap();
        let access = access(&store, &tools);
        let catalog = ResearchToolCatalog::new(access, "work", &[], None).unwrap();
        let selected = catalog.search(&ToolSearchQuery {
            category: Some(ToolCategory::CircuitSimulation),
            only_available: true,
            ..Default::default()
        });
        assert_eq!(selected.len(), 1);
        let tool = &catalog.inspect(&selected[0].name).unwrap().definition;
        assert!(catalog.is_executable(&tool.name));
        assert!(broker.requests.lock().unwrap().is_empty());
        let result = execute(
            access,
            Invocation {
                session: "work",
                run,
                name: &tool.name,
                arguments: &args,
            },
            &CancellationToken::new(),
            Instant::now() + Duration::from_secs(10),
        )
        .await;
        let requests = broker.requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        let request = &requests[0];
        assert_eq!(
            (
                &request.tool[..],
                &request.project[..],
                &request.session[..],
                &request.run[..]
            ),
            (ngspice::NAME, "study", "work", run)
        );
        assert_eq!(request.arguments, args);
        assert_eq!(request.subject["step_voltage_v"], 1.0);
        let names = ["rc_simulation.json", "rc_response.svg", "rc_sweep.csv"];
        if decision == Decision::Deny {
            assert_eq!(result.unwrap_err().code, "approval_declined");
            for name in names {
                assert_eq!(
                    store.publication("study", name, 1).unwrap_err().code,
                    "publication_not_found"
                );
            }
            continue;
        }
        let receipt = result.unwrap();
        assert_eq!(receipt.editions.len(), 3);
        let [report, svg, csv] = names.map(|name| {
            let (edition, bytes) = store.publication("study", name, 1).unwrap();
            assert!(receipt.editions.contains(&edition));
            assert_eq!(edition.run.as_deref(), Some(run));
            assert_eq!(edition.session.as_deref(), Some("work"));
            assert_eq!(edition.sha256, format!("{:x}", Sha256::digest(&bytes)));
            bytes
        });
        let data: Value = serde_json::from_slice(&report).unwrap();
        for (field, expected) in [
            (
                "measured_cutoff_hz",
                1.0 / (2.0 * std::f64::consts::PI * 0.001),
            ),
            ("measured_tau_s", 0.001),
            ("measured_rise_time_s", 0.001 * 9.0_f64.ln()),
            (
                "gain_at_theoretical_cutoff_v_per_v",
                std::f64::consts::FRAC_1_SQRT_2,
            ),
            ("phase_at_theoretical_cutoff_deg", -45.0),
        ] {
            assert!(
                (data[field].as_f64().unwrap() / expected - 1.0).abs() < 0.02,
                "{field}"
            );
        }
        assert_eq!(
            receipt.result["measured_cutoff_hz"],
            data["measured_cutoff_hz"]
        );
        let netlist = data["netlist"].as_str().unwrap().as_bytes();
        assert_eq!(
            data["netlist_sha256"],
            format!("{:x}", Sha256::digest(netlist))
        );
        for key in ["program_sha256", "stdout_sha256", "stderr_sha256"] {
            let digest = data[key].as_str().unwrap();
            assert_eq!(digest.len(), 64);
            assert!(digest.bytes().all(|ch| ch.is_ascii_hexdigit()));
        }
        let svg = std::str::from_utf8(&svg).unwrap();
        assert!(svg.contains("<svg") && svg.contains("</svg>"));
        assert!(svg.contains("AC magnitude (dB)") && svg.contains("Step response (V)"));
        assert!(!svg.contains("NaN"));
        let mut lines = std::str::from_utf8(&csv).unwrap().lines();
        assert_eq!(lines.next(), Some("frequency_hz,gain_v_per_v,phase_deg"));
        let rows: Vec<_> = lines.collect();
        let ac = data["ac_samples"].as_array().unwrap();
        assert_eq!(rows.len(), ac.len());
        for (row, sample) in rows.iter().zip(ac) {
            assert_eq!(row.split(',').count(), 3);
            for (value, field) in row
                .split(',')
                .zip(["frequency_hz", "gain_v_per_v", "phase_deg"])
            {
                assert!(
                    (value.parse::<f64>().unwrap() / sample[field].as_f64().unwrap() - 1.0).abs()
                        < 1e-12
                );
            }
        }
        println!("ngspice dispatch: cutoff={} Hz, tau={} s, rise={} s, program_sha256={}, netlist_sha256={}, stdout_sha256={}, stderr_sha256={}", data["measured_cutoff_hz"], data["measured_tau_s"], data["measured_rise_time_s"], data["program_sha256"], data["netlist_sha256"], data["stdout_sha256"], data["stderr_sha256"]);
    }
}
