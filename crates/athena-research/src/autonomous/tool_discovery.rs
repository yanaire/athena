//! Build a discovery snapshot without invoking tools or granting capabilities.
use athena_core::{EngineError, ToolDefinition};
use athena_runtime::chat_tools::{self, csv, dispatch, ngspice, Access, Capabilities, Tool};
use athena_storage::DesktopStore;
use athena_tooling::{code_mode, plugins::sdk::PluginManifest};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{btree_map::Entry, BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolCategory {
    LiteratureSearch,
    Browser,
    PythonNotebook,
    CsvAnalysis,
    SignalAnalysis,
    CircuitSimulation,
    CadModeling,
    RegisteredMcp,
    InstalledPlugin,
    RemoteCompute,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ToolAvailability {
    Available,
    Unavailable { reason: String },
    RequiresProjectGrant { capability: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolCostClass {
    LocalZeroCost,
    NetworkPublicApi,
    ExternalMetered,
    RemoteCompute,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolSummary {
    pub name: String,
    pub category: ToolCategory,
    pub short_description: String,
    pub availability: ToolAvailability,
    pub cost_class: ToolCostClass,
    pub requires_approval: bool,
    /// Adapter-specific execution cap, when known. Dispatch also enforces the run deadline.
    pub timeout_seconds: Option<u64>,
    pub result_kind: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolDescriptorRecord {
    pub summary: ToolSummary,
    pub definition: ToolDefinition,
    pub project_permissions: Vec<String>,
    pub code_mode_contract_hash: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct ToolSearchQuery {
    pub keyword: Option<String>,
    pub category: Option<ToolCategory>,
    pub only_available: bool,
}

pub struct ResearchToolCatalog {
    records: BTreeMap<String, ToolDescriptorRecord>,
}

/// Assemble the host's scoped chat tools and the approved local RC simulator.
pub fn registered_tools(
    store: &DesktopStore,
    project: &str,
    session: &str,
    capabilities: Capabilities,
) -> Result<Vec<Box<dyn Tool>>, EngineError> {
    let approval = capabilities.approval.clone();
    let mut tools = chat_tools::registered(store, project, session, capabilities)?;
    tools.extend(ngspice::tools(approval));
    Ok(tools)
}

struct Builtin {
    name: &'static str,
    category: ToolCategory,
    description: &'static str,
    unavailable: &'static str,
    result_kind: &'static str,
    permissions: &'static [&'static str],
    timeout_seconds: Option<u64>,
}

use ToolCategory::{
    Browser, CadModeling, CircuitSimulation, CsvAnalysis, LiteratureSearch, PythonNotebook,
    SignalAnalysis,
};

const BUILTINS: &[Builtin] = &[
    Builtin {
        name: "literature_search",
        category: LiteratureSearch,
        description: "Search Europe PMC and Crossref for scholarly literature and citations.",
        unavailable: "Literature search uses the separately authorized study workflow.",
        result_kind: "paper_records",
        permissions: &["network.public_api"],
        timeout_seconds: None,
    },
    Builtin {
        name: "current_browser_page",
        category: Browser,
        description: "Read the current Athena Browser page title or its scoped tab list.",
        unavailable: "The host has not bound an Athena Browser for this conversation.",
        result_kind: "browser_state",
        permissions: &["browser.read"],
        timeout_seconds: None,
    },
    Builtin {
        name: "browser_navigate",
        category: Browser,
        description: "Navigate the Athena Browser or select, reload, and close a tab.",
        unavailable: "The host has not bound an Athena Browser for this conversation.",
        result_kind: "browser_action",
        permissions: &["browser.navigate"],
        timeout_seconds: None,
    },
    Builtin {
        name: csv::NAME,
        category: CsvAnalysis,
        description: "Compute statistics and missing counts for the selected CSV attachment.",
        unavailable: "Attach an eligible CSV to this conversation.",
        result_kind: "csv_statistics",
        permissions: &["artifact.read", "artifact.publish"],
        timeout_seconds: None,
    },
    Builtin {
        name: "study_python_classification",
        category: PythonNotebook,
        description: "Run a frozen synthetic classification protocol in local Python.",
        unavailable: "The study must bind a frozen classification protocol.",
        result_kind: "classification_results",
        permissions: &["process.local", "artifact.publish"],
        timeout_seconds: Some(90),
    },
    Builtin {
        name: "study_python_verification",
        category: PythonNotebook,
        description: "Replay synthetic classification in a fresh local Python process.",
        unavailable: "The study must bind a frozen protocol and baseline and proposed results.",
        result_kind: "verification",
        permissions: &["process.local", "artifact.publish"],
        timeout_seconds: Some(90),
    },
    Builtin {
        name: "study_signal_rms",
        category: SignalAnalysis,
        description: "Measure RMS in a selected interval of an exact signal recording edition, including EMG.",
        unavailable: "The study must bind a selected recording and interval.",
        result_kind: "signal_rms",
        permissions: &["artifact.read", "artifact.publish"],
        timeout_seconds: None,
    },
    Builtin {
        name: "study_signal_verification",
        category: SignalAnalysis,
        description: "Replay signal RMS for the exact selected recording edition and interval, including EMG.",
        unavailable: "The study must bind a selected recording interval and prior measurement.",
        result_kind: "verification",
        permissions: &["artifact.read", "artifact.publish"],
        timeout_seconds: None,
    },
    Builtin {
        name: ngspice::NAME,
        category: CircuitSimulation,
        description: "Simulate a fixed RC low-pass filter and measure its cutoff and step response with local ngspice.",
        unavailable: "The host has not bound the local ngspice tool for this conversation.",
        result_kind: "rc_measurement",
        permissions: &["process.local", "artifact.publish"],
        timeout_seconds: Some(5),
    },
    Builtin {
        name: "freecad_create_model",
        category: CadModeling,
        description: "Create and verify an editable FreeCAD model and STEP solid.",
        unavailable: "The host has not bound an installed FreeCAD tool for this conversation.",
        result_kind: "cad_files",
        permissions: &["process.local", "artifact.publish"],
        timeout_seconds: Some(45),
    },
    Builtin {
        name: "freecad_create_bracket",
        category: CadModeling,
        description: "Create and verify an editable FreeCAD L-bracket with two through-holes.",
        unavailable: "The host has not bound an installed FreeCAD tool for this conversation.",
        result_kind: "cad_files",
        permissions: &["process.local", "artifact.publish"],
        timeout_seconds: Some(45),
    },
];

impl ResearchToolCatalog {
    /// Pass manifests from the host's installed plugins. A manifest describes its required
    /// grants; only a matching tool in the scoped dispatcher can be reported as executable.
    pub fn new(
        access: Access<'_>,
        session: &str,
        plugin_manifests: &[PluginManifest],
        remote_availability: Option<ToolAvailability>,
    ) -> Result<Self, EngineError> {
        let mut catalog = Self {
            records: BTreeMap::new(),
        };
        let mut definitions = BTreeMap::new();
        for definition in dispatch::discover(access, session)? {
            definitions.insert(definition.name.clone(), definition);
        }
        for builtin in BUILTINS {
            let (definition, availability) = match definitions.remove(builtin.name) {
                Some(definition) => (definition, ToolAvailability::Available),
                None => (
                    if builtin.name == ngspice::NAME {
                        ngspice::definition()
                    } else {
                        unbound_definition(builtin.name, builtin.description)
                    },
                    unavailable(builtin.unavailable),
                ),
            };
            catalog.add_descriptor(chat_record(definition, availability))?;
        }
        let mut plugin_ids = BTreeSet::new();
        for manifest in plugin_manifests {
            manifest.validate()?;
            if !plugin_ids.insert(&manifest.plugin_id) {
                return Err(invalid_registry("SDK plugin IDs must be unique."));
            }
            let supported = manifest
                .supported_platforms
                .iter()
                .any(|os| os == std::env::consts::OS);
            // SDK project grants cover the full manifest permission set.
            let permissions: Vec<_> = manifest
                .required_permissions
                .iter()
                .map(|permission| format!("{}:{}", permission.capability_id, permission.scope))
                .collect();
            for tool in &manifest.tools {
                let capability = format!("tool.run:{}", tool.name);
                let name = format!("{}:{}", manifest.plugin_id, tool.name);
                let descriptor = ToolDescriptorRecord {
                    summary: ToolSummary {
                        name: name.clone(),
                        category: ToolCategory::InstalledPlugin,
                        short_description: compact(&tool.description),
                        availability: if supported {
                            ToolAvailability::RequiresProjectGrant { capability }
                        } else {
                            unavailable("The SDK plugin does not support this host platform.")
                        },
                        cost_class: if manifest
                            .network_requirements
                            .as_ref()
                            .is_some_and(|origins| !origins.is_empty())
                        {
                            ToolCostClass::ExternalMetered
                        } else {
                            ToolCostClass::LocalZeroCost
                        },
                        requires_approval: true,
                        timeout_seconds: Some(10),
                        result_kind: "plugin_result".into(),
                    },
                    definition: ToolDefinition {
                        name,
                        description: tool.description.clone(),
                        parameters: tool.input_schema.clone(),
                    },
                    project_permissions: permissions.clone(),
                    code_mode_contract_hash: None,
                };
                let live = definitions.remove(&descriptor.summary.name);
                if live.is_some() && !supported {
                    return Err(invalid_registry(
                        "A registered SDK binding is unsupported on this platform.",
                    ));
                }
                catalog.add_descriptor(with_binding(descriptor, live)?)?;
            }
        }
        for contract in code_mode::catalog() {
            let descriptor = code_mode_record(&contract)?;
            let live = definitions.remove(&descriptor.summary.name);
            catalog.add_descriptor(with_binding(descriptor, live)?)?;
        }
        let name = "remote_compute";
        let description = "Run an approved job on a separately configured remote compute target.";
        let definition = definitions.remove(name);
        let availability = match (definition.is_some(), remote_availability) {
            (true, None | Some(ToolAvailability::Available)) => ToolAvailability::Available,
            (false, None | Some(ToolAvailability::Available)) => {
                unavailable("The host has not bound a remote compute target for this conversation.")
            }
            (_, Some(status)) => status,
        };
        catalog.add_descriptor(ToolDescriptorRecord {
            summary: ToolSummary {
                name: name.into(),
                category: ToolCategory::RemoteCompute,
                short_description: description.into(),
                availability,
                cost_class: ToolCostClass::RemoteCompute,
                requires_approval: true,
                timeout_seconds: None,
                result_kind: "job_receipt".into(),
            },
            definition: definition.unwrap_or_else(|| unbound_definition(name, description)),
            project_permissions: vec!["compute.remote".into()],
            code_mode_contract_hash: None,
        })?;
        for definition in definitions.into_values() {
            catalog.add_descriptor(chat_record(definition, ToolAvailability::Available))?;
        }
        Ok(catalog)
    }

    fn add_descriptor(&mut self, descriptor: ToolDescriptorRecord) -> Result<(), EngineError> {
        let Entry::Vacant(entry) = self.records.entry(descriptor.summary.name.clone()) else {
            return Err(invalid_registry("Research tool names must be unique."));
        };
        entry.insert(descriptor);
        Ok(())
    }

    pub fn search(&self, query: &ToolSearchQuery) -> Vec<ToolSummary> {
        let keyword = query
            .keyword
            .as_deref()
            .unwrap_or_default()
            .trim()
            .to_lowercase();
        let words: Vec<_> = keyword.split_whitespace().collect();
        self.records
            .values()
            .filter(|record| {
                let summary = &record.summary;
                query
                    .category
                    .is_none_or(|category| summary.category == category)
                    && (!query.only_available
                        || summary.availability == ToolAvailability::Available)
                    && (words.is_empty() || {
                        let name = summary.name.to_lowercase();
                        let short = summary.short_description.to_lowercase();
                        let description = record.definition.description.to_lowercase();
                        words.iter().all(|word| {
                            name.contains(word)
                                || short.contains(word)
                                || description.contains(word)
                        })
                    })
            })
            .map(|record| record.summary.clone())
            .collect()
    }

    pub fn inspect(&self, name: &str) -> Result<&ToolDescriptorRecord, EngineError> {
        self.records.get(name).ok_or_else(|| {
            EngineError::new(
                "research_tool_not_found",
                "The tool is not in this research catalog.",
            )
        })
    }

    pub fn recommend_for_goal(&self, goal: &str) -> Vec<ToolSummary> {
        use ToolCategory::{InstalledPlugin, RegisteredMcp, RemoteCompute};

        let patterns: &[(ToolCategory, &[&str], &[&str])] = &[
            (
                CircuitSimulation,
                &[
                    "rc", "filter", "filters", "circuit", "circuits", "spice", "ngspice", "lowpass",
                ],
                &["회로", "필터"],
            ),
            (
                SignalAnalysis,
                &[
                    "emg",
                    "semg",
                    "signal",
                    "signals",
                    "rms",
                    "waveform",
                    "waveforms",
                ],
                &["근전도", "신호"],
            ),
            (
                PythonNotebook,
                &[
                    "python",
                    "notebook",
                    "notebooks",
                    "classification",
                    "emg",
                    "semg",
                    "signal",
                    "signals",
                    "rms",
                ],
                &["근전도", "신호", "노트북"],
            ),
            (
                LiteratureSearch,
                &[
                    "literature",
                    "paper",
                    "papers",
                    "citation",
                    "citations",
                    "crossref",
                    "pmc",
                ],
                &["논문", "문헌"],
            ),
            (
                Browser,
                &["browser", "browse", "navigate", "tabs"],
                &["브라우저"],
            ),
            (CsvAnalysis, &["csv", "spreadsheet"], &["스프레드시트"]),
            (CadModeling, &["cad", "freecad", "bracket"], &["캐드"]),
            (RegisteredMcp, &["mcp"], &[]),
            (InstalledPlugin, &["plugin", "plugins"], &["플러그인"]),
            (RemoteCompute, &["remote", "slurm", "cluster"], &["원격"]),
        ];
        let goal = goal.to_lowercase();
        let terms = words(&goal);
        let categories: Vec<_> = patterns
            .iter()
            .filter(|(_, keywords, phrases)| {
                keywords.iter().any(|word| terms.contains(word))
                    || phrases.iter().any(|phrase| goal.contains(phrase))
            })
            .map(|(category, _, _)| *category)
            .collect();
        let mut matches: Vec<_> = self
            .records
            .values()
            .filter_map(|record| {
                let summary = &record.summary;
                let name = summary.name.to_lowercase();
                let name_words = words(&name);
                let named = !name_words.is_empty()
                    && terms
                        .windows(name_words.len())
                        .any(|term| term == name_words);
                let category = categories
                    .iter()
                    .position(|category| *category == summary.category);
                (named || category.is_some()).then_some((
                    (
                        summary.availability != ToolAvailability::Available,
                        !named,
                        category,
                    ),
                    summary,
                ))
            })
            .collect();
        matches.sort_by_key(|(rank, _)| *rank);
        matches
            .into_iter()
            .map(|(_, summary)| summary.clone())
            .collect()
    }

    /// An executable tool is bound to this session's chat dispatch. Its approval,
    /// input validation, cancellation and permissions are still checked there.
    pub fn is_executable(&self, name: &str) -> bool {
        self.records
            .get(name)
            .is_some_and(|record| record.summary.availability == ToolAvailability::Available)
    }
}

fn words(text: &str) -> Vec<&str> {
    text.split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect()
}

fn with_binding(
    mut descriptor: ToolDescriptorRecord,
    live: Option<ToolDefinition>,
) -> Result<ToolDescriptorRecord, EngineError> {
    if let Some(definition) = live {
        if descriptor.definition.parameters != definition.parameters {
            return Err(invalid_registry(
                "Registered tool schema differs from its discovery descriptor.",
            ));
        }
        descriptor.definition = definition;
        descriptor.summary.availability = ToolAvailability::Available;
    }
    Ok(descriptor)
}

fn invalid_registry(message: &str) -> EngineError {
    EngineError::new("invalid_tool_registry", message)
}

fn chat_record(definition: ToolDefinition, availability: ToolAvailability) -> ToolDescriptorRecord {
    let builtin = BUILTINS
        .iter()
        .find(|builtin| builtin.name == definition.name);
    // Opaque host bindings use MCP defaults because the host alone knows whether a
    // loopback server forwards requests to a metered endpoint.
    let (category, description, result_kind, permissions, timeout_seconds) = builtin.map_or(
        (
            ToolCategory::RegisteredMcp,
            definition.description.as_str(),
            "structured_result",
            &["mcp.invoke"][..],
            None,
        ),
        |builtin| {
            (
                builtin.category,
                builtin.description,
                builtin.result_kind,
                builtin.permissions,
                builtin.timeout_seconds,
            )
        },
    );
    let cost_class = match category {
        LiteratureSearch => ToolCostClass::NetworkPublicApi,
        ToolCategory::RegisteredMcp => ToolCostClass::ExternalMetered,
        _ if definition.name == "browser_navigate" => ToolCostClass::NetworkPublicApi,
        _ => ToolCostClass::LocalZeroCost,
    };
    ToolDescriptorRecord {
        summary: ToolSummary {
            name: definition.name.clone(),
            category,
            short_description: compact(description),
            availability,
            cost_class,
            requires_approval: definition.name != "current_browser_page",
            timeout_seconds: if definition.name.starts_with("mcp_") {
                Some(10)
            } else {
                timeout_seconds
            },
            result_kind: result_kind.into(),
        },
        definition,
        project_permissions: permissions
            .iter()
            .map(|permission| (*permission).into())
            .collect(),
        code_mode_contract_hash: None,
    }
}

fn code_mode_record(contract: &Value) -> Result<ToolDescriptorRecord, EngineError> {
    let invalid = || invalid_registry("Code Mode supplied an incomplete contract.");
    let name = contract["id"].as_str().ok_or_else(invalid)?;
    let hash = contract["hash"].as_str().ok_or_else(invalid)?;
    let (category, description, capability, result_kind) = match name {
        code_mode::READ => (
            ToolCategory::InstalledPlugin,
            "Read bounded UTF-8 from a granted project edition and exact digest.",
            "artifact.read",
            "edition_text",
        ),
        code_mode::CSV => (
            CsvAnalysis,
            "Compute statistics for bounded CSV text in Code Mode.",
            "code_mode.tool",
            "csv_statistics",
        ),
        _ => return Err(invalid()),
    };
    Ok(ToolDescriptorRecord {
        summary: ToolSummary {
            name: name.into(),
            category,
            short_description: description.into(),
            availability: ToolAvailability::RequiresProjectGrant {
                capability: capability.into(),
            },
            cost_class: ToolCostClass::LocalZeroCost,
            requires_approval: true,
            timeout_seconds: None,
            result_kind: result_kind.into(),
        },
        definition: ToolDefinition {
            name: name.into(),
            description: contract["description"]
                .as_str()
                .unwrap_or(description)
                .into(),
            parameters: contract
                .get("inputSchema")
                .filter(|value| value.is_object())
                .ok_or_else(invalid)?
                .clone(),
        },
        project_permissions: vec![capability.into()],
        code_mode_contract_hash: Some(hash.into()),
    })
}

fn unavailable(reason: &str) -> ToolAvailability {
    ToolAvailability::Unavailable {
        reason: reason.into(),
    }
}

fn unbound_definition(name: &str, description: &str) -> ToolDefinition {
    ToolDefinition {
        name: name.into(),
        description: description.into(),
        // A missing adapter supplies no callable input schema.
        parameters: json!(false),
    }
}

fn compact(description: &str) -> String {
    let mut chars = description.chars();
    let mut short: String = chars.by_ref().take(160).collect();
    if chars.next().is_some() {
        short.push('…');
    }
    short
}
