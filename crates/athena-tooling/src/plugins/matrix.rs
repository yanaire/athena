//! Deterministic SDK support report. Only this host is probed. Target lists
//! describe manifest eligibility and never imply that a tool is installed.
use super::{
    discovery::{self, Discovery},
    policy::{Platform, PlatformIsolation, PolicyVerification},
};
use athena_core::EngineError;
use serde::Serialize;
use std::{collections::BTreeMap, path::Path};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Serialize)]
pub struct ToolSupport {
    pub plugin_id: Option<String>,
    pub declared_platforms: Vec<String>,
    pub declared_architectures: Vec<String>,
    pub host_discovery: Discovery,
}

#[derive(Debug, Serialize)]
pub struct PlatformSupport {
    pub platform: Platform,
    pub required_isolation: PlatformIsolation,
    pub verification: PolicyVerification,
}

#[derive(Debug, Serialize)]
pub struct SupportMatrix {
    pub host: Platform,
    pub architecture: &'static str,
    pub platforms: Vec<PlatformSupport>,
    pub tools: BTreeMap<&'static str, ToolSupport>,
}

pub async fn support_matrix(
    root: &Path,
    cancel: &CancellationToken,
) -> Result<SupportMatrix, EngineError> {
    let mut tools = BTreeMap::new();
    for (id, names) in [
        ("scientific-python", &["NumPy", "SciPy"][..]),
        ("biomedical-python", &["NeuroKit2", "MNE", "WFDB"]),
        ("ngspice", &["ngspice"]),
        ("kicad", &["KiCad"]),
        ("cadquery", &["CadQuery"]),
        ("gmsh-scipy", &["Gmsh", "scikit-fem"]),
        ("scikit-learn", &["scikit-learn"]),
        ("pytorch-cpu", &["PyTorch CPU"]),
    ] {
        let plugin = super::by_id(id)?;
        let discovery = discovery::discover(plugin, root, cancel).await?;
        for &name in names {
            tools.insert(
                name,
                ToolSupport {
                    plugin_id: Some(id.to_owned()),
                    declared_platforms: plugin.manifest.platforms.clone(),
                    declared_architectures: plugin.manifest.architectures.clone(),
                    host_discovery: discovery.clone(),
                },
            );
        }
    }
    tools.insert(
        "FreeCAD",
        ToolSupport {
            plugin_id: None,
            declared_platforms: vec![],
            declared_architectures: vec![],
            host_discovery: discovery::freecad(),
        },
    );
    let platforms = [Platform::Linux, Platform::MacOs, Platform::Windows]
        .into_iter()
        .map(|platform| PlatformSupport {
            platform,
            required_isolation: platform.required_isolation(),
            verification: platform.declaration_status(),
        })
        .collect();
    Ok(SupportMatrix {
        host: Platform::host(),
        architecture: std::env::consts::ARCH,
        platforms,
        tools,
    })
}
