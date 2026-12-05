//! Integration tests against the distributable packages, including their original bytes.
use athena_core::v040::SurfacePlacement;
use athena_tooling::plugins::sdk::{CatalogEntry, PluginPackage, PluginRuntime, RUNTIME_VERSION};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, fs, path::Path};
use tempfile::TempDir;

const RC: &str = "rc-circuit-analyzer";
const BIO: &str = "biosignal-stats";
const CSV: &str = "csv-experiment-compare";

fn examples() -> &'static Path {
    Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/plugins"
    ))
}

fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn discover() -> PluginRuntime {
    PluginRuntime::discover_from_dir(examples()).unwrap()
}

fn package<'a>(runtime: &'a PluginRuntime, id: &str) -> &'a PluginPackage {
    runtime
        .list()
        .find_map(|entry| match entry {
            CatalogEntry::Package(p) if p.manifest().plugin_id == id => Some(p),
            _ => None,
        })
        .unwrap()
}

// Recompute from the bytes on disk, independently of the runtime's snapshot.
fn package_pin(id: &str) -> String {
    let dir = examples().join(id);
    let parts = ["plugin.json", "tool.py", "surface.html"]
        .map(|name| sha256(&fs::read(dir.join(name)).unwrap()));
    sha256(parts.concat().as_bytes())
}

#[test]
fn discovers_and_validates_the_three_distributable_packages() {
    let runtime = discover();
    let ids: BTreeSet<_> = runtime
        .list()
        .filter_map(|e| match e {
            CatalogEntry::Package(p) => Some(p.manifest().plugin_id.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(ids, BTreeSet::from([RC, BIO, CSV]));

    for (id, name) in [(RC, "analyze"), (BIO, "summarize"), (CSV, "compare")] {
        let p = package(&runtime, id);
        let m = p.manifest();
        m.validate().unwrap();
        assert_eq!(m.runtime_compatibility, RUNTIME_VERSION);
        assert_eq!(m.tools.len(), 1);
        assert_eq!(m.tools[0].name, name);
        assert_eq!(m.surfaces.len(), 1);
        assert_eq!(m.surfaces[0].placement, SurfacePlacement::Workspace);
        assert_eq!(m.surfaces[0].id, "results");
        let html = fs::read_to_string(examples().join(id).join("surface.html")).unwrap();
        assert_eq!(p.surface_html("results"), Some(html.as_str()));
        assert_eq!(p.digest(), package_pin(id));
    }
}

fn copy_rc_package() -> TempDir {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join(RC);
    fs::create_dir(&dir).unwrap();
    for name in ["plugin.json", "tool.py", "surface.html"] {
        fs::copy(examples().join(RC).join(name), dir.join(name)).unwrap();
    }
    root
}

fn rejects_manifest(change: impl FnOnce(&mut Value), code: &str) {
    let root = copy_rc_package();
    let path = root.path().join(RC).join("plugin.json");
    let mut value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    change(&mut value);
    fs::write(path, serde_json::to_vec(&value).unwrap()).unwrap();
    let err = PluginRuntime::discover_from_dir(root.path())
        .err()
        .expect("invalid package registered");
    assert_eq!(err.code, code, "{err:?}");
}

#[test]
fn rejects_invalid_manifests_and_unsupported_schemas() {
    rejects_manifest(|m| m["schema_version"] = json!(2), "plugin_manifest");
    rejects_manifest(
        |m| m["runtime_compatibility"] = json!("*"),
        "plugin_manifest",
    );
    rejects_manifest(|m| m["unexpected"] = json!(true), "plugin_manifest");
    rejects_manifest(
        |m| m["tools"][0]["input_schema"] = json!({"type":"array"}),
        "mcp_unsupported_schema",
    );
}

#[test]
fn rejects_traversal_in_package_tool_and_surface_entries() {
    assert_eq!(
        PluginPackage::from_dir(examples(), "../plugins")
            .err()
            .unwrap()
            .code,
        "plugin_manifest"
    );
    rejects_manifest(
        |m| m["installation_requirements"]["entry"] = json!("../tool.py"),
        "plugin_manifest",
    );
    rejects_manifest(
        |m| m["surfaces"][0]["entry"] = json!("../surface.html"),
        "plugin_manifest",
    );
}

#[test]
fn rejects_wildcard_and_undeclared_capabilities() {
    rejects_manifest(
        |m| m["required_permissions"][1]["scope"] = json!("*"),
        "plugin_manifest",
    );
    rejects_manifest(
        |m| m["required_permissions"][1]["capabilityId"] = json!("filesystem.write"),
        "plugin_manifest",
    );
    rejects_manifest(
        |m| m["network_requirements"] = json!(["https://*.example.org"]),
        "plugin_manifest",
    );
    rejects_manifest(
        |m| m["surfaces"][0]["csp"]["connect_domains"] = json!(["https://example.org"]),
        "plugin_manifest",
    );
}

#[cfg(target_os = "linux")]
mod execution {
    use super::*;
    use athena_core::{
        engineering::ExecutionStatus,
        v040::{PermissionGrant, ToolInvocation},
        EngineError,
    };
    use athena_tooling::plugins::sdk::{PythonExecutor, ToolResult};
    use tokio_util::sync::CancellationToken;

    const PROJECT: &str = "bench-a";

    fn rc_input() -> Value {
        json!({"resistance_ohm": 1000, "capacitance_f": 1e-6})
    }

    fn approve(runtime: &mut PluginRuntime, id: &str, tool: &str) -> PermissionGrant {
        runtime.enable(id).unwrap();
        let required = package(runtime, id).manifest().required_permissions.clone();
        let grants = runtime
            .negotiate_permissions(PROJECT, id, &required)
            .unwrap();
        assert_eq!(grants.len(), required.len());
        for cap in &required {
            let g = grants.iter().find(|g| g.capability == *cap).unwrap();
            g.validate().unwrap();
            assert_eq!(g.project_id, PROJECT);
            let scope = json!([PROJECT, id, package_pin(id), cap]);
            assert_eq!(g.scope_digest, Some(sha256(scope.to_string().as_bytes())));
        }
        grants
            .into_iter()
            .find(|g| g.capability.capability_id == "tool.run" && g.capability.scope == tool)
            .unwrap()
    }

    fn invocation(
        id: &str,
        tool: &str,
        args: Value,
        grant: Option<PermissionGrant>,
    ) -> ToolInvocation {
        ToolInvocation {
            invocation_id: format!("invoke-{id}-{tool}"),
            project_id: PROJECT.into(),
            plugin_id: Some(id.into()),
            tool_name: tool.into(),
            arguments: args,
            grant,
            selection: None,
        }
    }

    async fn invoke(
        runtime: &PluginRuntime,
        call: ToolInvocation,
    ) -> Result<ToolResult, EngineError> {
        runtime
            .invoke_tool(call, &PythonExecutor::default(), &CancellationToken::new())
            .await
    }

    async fn completed(runtime: &PluginRuntime, call: ToolInvocation) -> Value {
        let id = call.plugin_id.as_ref().unwrap().clone();
        let invocation_id = call.invocation_id.clone();
        let source = format!("{id}/{}", call.tool_name);
        let ToolResult { receipt, output } = invoke(runtime, call).await.unwrap();
        receipt.validate().unwrap();
        assert_eq!(receipt.status, ExecutionStatus::Completed, "{receipt:?}");
        assert_eq!(receipt.exit_code, Some(0));
        assert_eq!(receipt.project_id, PROJECT);
        assert_eq!(receipt.invocation_id, invocation_id);
        let value = output.unwrap();
        assert_eq!(
            receipt.output_digests,
            [sha256(&serde_json::to_vec(&value).unwrap())]
        );
        assert_eq!(receipt.provenance.source_id, source);
        assert_eq!(receipt.provenance.source_kind, "plugin_tool");
        assert_eq!(receipt.provenance.project_id, PROJECT);
        assert_eq!(receipt.provenance.tool_version.as_deref(), Some("1.0.0"));
        assert_eq!(receipt.provenance.digest, Some(package_pin(&id)));
        value
    }

    fn near(actual: &Value, expected: f64) {
        assert!(
            (actual.as_f64().unwrap() - expected).abs() < 1e-9,
            "{actual} != {expected}"
        );
    }

    #[tokio::test]
    async fn rc_half_power_point_and_receipt() {
        let mut runtime = discover();
        let grant = approve(&mut runtime, RC, "analyze");
        let result = completed(&runtime, invocation(RC, "analyze", rc_input(), Some(grant))).await;
        near(&result["time_constant_s"], 0.001);
        near(&result["cutoff_hz"], 159.15494309189535);
        let points = result["points"].as_array().unwrap();
        assert_eq!(points.len(), 3);
        near(&points[1]["frequency_hz"], 159.15494309189535);
        near(&points[1]["gain"], std::f64::consts::FRAC_1_SQRT_2);
        near(&points[1]["gain_db"], -3.01029995664);
        near(&points[1]["phase_deg"], -45.0);
        near(&result["verification"]["half_power_error"], 0.0);
    }

    #[tokio::test]
    async fn biosignal_channel_statistics_and_receipt() {
        let mut runtime = discover();
        let grant = approve(&mut runtime, BIO, "summarize");
        let args = json!({"csv":"ECG,EMG\n-3,0\n3,0\n", "noise_rms":1.0});
        let result = completed(&runtime, invocation(BIO, "summarize", args, Some(grant))).await;
        assert_eq!(result["noise_method"], "reference_rms");
        let channels = result["channels"].as_array().unwrap();
        assert_eq!(channels.len(), 2);
        assert_eq!(channels[0]["name"], "ECG");
        assert_eq!(channels[0]["samples"], 2);
        near(&channels[0]["mean"], 0.0);
        near(&channels[0]["std"], 3.0);
        near(&channels[0]["rms"], 3.0);
        near(&channels[0]["peak_to_peak"], 6.0);
        near(&channels[0]["snr_db"], 9.542425094393);
        assert_eq!(channels[0]["snr_status"], "finite");
        assert_eq!(channels[1]["name"], "EMG");
        assert_eq!(channels[1]["snr_status"], "zero_signal");
        assert!(channels[1].get("snr_db").is_none());
    }

    #[tokio::test]
    async fn csv_metric_means_classification_and_receipt() {
        let mut runtime = discover();
        let grant = approve(&mut runtime, CSV, "compare");
        let args = json!({"baseline_csv":"latency,score\n8,80\n12,120\n",
            "candidate_csv":"latency,score\n10,90\n14,120\n","lower_is_better":["latency"]});
        let result = completed(&runtime, invocation(CSV, "compare", args, Some(grant))).await;
        let metrics = result["metrics"].as_array().unwrap();
        assert_eq!(metrics.len(), 2);
        for (m, (name, baseline, candidate, delta, percent, class)) in metrics.iter().zip([
            ("latency", 10., 12., 2., 20., "regression"),
            ("score", 100., 105., 5., 5., "pass"),
        ]) {
            assert_eq!(m["name"], name);
            near(&m["baseline"], baseline);
            near(&m["candidate"], candidate);
            near(&m["delta"], delta);
            near(&m["percent_change"], percent);
            assert_eq!(m["classification"], class);
        }
        assert_eq!(result["regressions"], 1);
    }

    #[tokio::test]
    async fn requires_current_grant_for_exact_project_and_tool() {
        let mut runtime = discover();
        let grant = approve(&mut runtime, RC, "analyze");
        let caps = package(&runtime, RC)
            .manifest()
            .required_permissions
            .clone();
        assert_eq!(
            runtime
                .negotiate_permissions(PROJECT, RC, &caps[..1])
                .unwrap_err()
                .code,
            "plugin_permission"
        );
        let mut call = invocation(RC, "analyze", rc_input(), None);
        assert_eq!(
            invoke(&runtime, call.clone()).await.unwrap_err().code,
            "plugin_permission"
        );
        call.grant = Some(grant.clone());
        call.project_id = "bench-b".into();
        assert_eq!(
            invoke(&runtime, call.clone()).await.unwrap_err().code,
            "cross_project_reference"
        );
        call.grant.as_mut().unwrap().project_id = call.project_id.clone();
        assert_eq!(
            invoke(&runtime, call).await.unwrap_err().code,
            "plugin_permission"
        );
        let reissued = runtime.negotiate_permissions(PROJECT, RC, &caps).unwrap();
        let selection = reissued
            .into_iter()
            .find(|g| g.capability.capability_id == "selection.send")
            .unwrap();
        for wrong in [selection, grant] {
            let call = invocation(RC, "analyze", rc_input(), Some(wrong));
            assert_eq!(
                invoke(&runtime, call).await.unwrap_err().code,
                "plugin_permission"
            );
        }
    }

    #[tokio::test]
    async fn disabling_and_uninstalling_revoke_access() {
        let mut runtime = discover();
        let caps = package(&runtime, RC)
            .manifest()
            .required_permissions
            .clone();
        assert_eq!(
            runtime
                .negotiate_permissions(PROJECT, RC, &caps)
                .unwrap_err()
                .code,
            "plugin_permission"
        );
        let grant = approve(&mut runtime, RC, "analyze");
        let call = invocation(RC, "analyze", rc_input(), Some(grant));
        runtime.disable(RC).unwrap();
        assert_eq!(
            invoke(&runtime, call.clone()).await.unwrap_err().code,
            "plugin_permission"
        );
        runtime.enable(RC).unwrap();
        assert_eq!(
            invoke(&runtime, call.clone()).await.unwrap_err().code,
            "plugin_permission"
        );
        let fresh = approve(&mut runtime, RC, "analyze");
        runtime.uninstall(RC).unwrap();
        assert!(!runtime.list().any(|e| e.id() == RC));
        assert_eq!(
            invoke(
                &runtime,
                ToolInvocation {
                    grant: Some(fresh),
                    ..call
                }
            )
            .await
            .unwrap_err()
            .code,
            "plugin_permission"
        );
    }

    #[tokio::test]
    async fn cancelled_invocation_has_no_output_or_digest() {
        let mut runtime = discover();
        let grant = approve(&mut runtime, RC, "analyze");
        let cancel = CancellationToken::new();
        cancel.cancel();
        let call = invocation(RC, "analyze", rc_input(), Some(grant));
        let result = runtime
            .invoke_tool(call, &PythonExecutor::default(), &cancel)
            .await
            .unwrap();
        assert_eq!(result.receipt.status, ExecutionStatus::Cancelled);
        assert_eq!(result.receipt.summary, "cancelled");
        assert!(result.receipt.exit_code.is_none());
        assert!(result.output.is_none() && result.receipt.output_digests.is_empty());
    }

    #[tokio::test]
    async fn worker_error_is_isolated_from_concurrent_tool_and_retry() {
        let mut runtime = discover();
        let bio = approve(&mut runtime, BIO, "summarize");
        let rc = approve(&mut runtime, RC, "analyze");
        // One sample passes the manifest but fails the worker's statistical precondition.
        let bad = invocation(
            BIO,
            "summarize",
            json!({"csv":"ECG\n1\n"}),
            Some(bio.clone()),
        );
        let healthy = invocation(RC, "analyze", rc_input(), Some(rc));
        let (failed, good) = tokio::join!(invoke(&runtime, bad), completed(&runtime, healthy));
        let failed = failed.unwrap();
        assert_eq!(failed.receipt.status, ExecutionStatus::Failed);
        assert_eq!(failed.receipt.summary, "plugin_output");
        assert!(failed.receipt.exit_code.is_some_and(|code| code != 0));
        assert!(failed.output.is_none() && failed.receipt.output_digests.is_empty());
        near(&good["time_constant_s"], 0.001);
        let retry = invocation(BIO, "summarize", json!({"csv":"ECG\n1\n3\n"}), Some(bio));
        near(
            &completed(&runtime, retry).await["channels"][0]["mean"],
            2.0,
        );
    }
}
