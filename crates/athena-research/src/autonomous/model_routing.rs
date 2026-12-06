//! Routing and accounting for host-controlled research phases. Only the host
//! supplies bindings, verifies local destinations, approves hosted pricing,
//! and records usage from its own dispatches. Serialized values alone confer
//! no authority to dispatch a request.

use super::{invalid, Result};
use athena_core::EngineError;
use athena_providers::ProviderKind;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResearchPhaseRole {
    ChiefPlanning,
    LiteratureAnalysis,
    ExperimentDesign,
    CodeExecution,
    IndependentVerification,
    ManuscriptWriting,
}

impl ResearchPhaseRole {
    pub const ALL: [Self; 6] = [
        Self::ChiefPlanning,
        Self::LiteratureAnalysis,
        Self::ExperimentDesign,
        Self::CodeExecution,
        Self::IndependentVerification,
        Self::ManuscriptWriting,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelPricing {
    /// The host has verified that the configured endpoint serves this model locally.
    LocalZeroCost,
    KnownUsdPerMillion {
        input_usd: f64,
        output_usd: f64,
    },
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PhaseModelBinding {
    pub role: ResearchPhaseRole,
    pub provider_id: String,
    pub model_id: String,
    pub pricing: ModelPricing,
}

impl PhaseModelBinding {
    fn price(&self, budget: &ResearchBudget, usage: ResearchUsage) -> Result<f64> {
        if [&self.provider_id, &self.model_id].into_iter().any(|id| {
            id.is_empty()
                || id.len() > 256
                || id.chars().any(|c| c.is_whitespace() || c.is_control())
        }) {
            return Err(invalid("Expected a valid research provider and model ID."));
        }

        match self.pricing {
            ModelPricing::LocalZeroCost => match self.provider_id.parse::<ProviderKind>() {
                Ok(ProviderKind::Ollama) => {
                    let model = self.model_id.to_ascii_lowercase();
                    if model.ends_with(":cloud") || model.ends_with("-cloud") {
                        return Err(unknown_cost());
                    }
                    Ok(0.0)
                }
                Ok(ProviderKind::LlamaCpp | ProviderKind::LmStudio | ProviderKind::MlxLm) => {
                    Ok(0.0)
                }
                _ => Err(unknown_cost()),
            },
            ModelPricing::KnownUsdPerMillion {
                input_usd,
                output_usd,
            } => {
                if !valid_usd(input_usd) || !valid_usd(output_usd) {
                    return Err(budget_exceeded("Invalid research model pricing."));
                }
                if budget.max_cost_usd.is_none_or(|cap| !valid_usd(cap)) {
                    return Err(budget_exceeded("Hosted research requires a valid USD cap."));
                }
                if !budget.hosted_cost_approved {
                    return Err(EngineError::new(
                        "approval_required",
                        "Hosted research cost requires explicit approval.",
                    ));
                }
                estimate_cost(usage, input_usd, output_usd)
            }
            ModelPricing::Unknown => Err(unknown_cost()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelRoutingTable {
    pub bindings: BTreeMap<ResearchPhaseRole, PhaseModelBinding>,
}

impl ModelRoutingTable {
    /// Use for an Ollama endpoint and model the host has verified as local.
    pub fn local_ollama_default(model_id: &str) -> Self {
        Self {
            bindings: ResearchPhaseRole::ALL
                .into_iter()
                .map(|role| {
                    (
                        role,
                        PhaseModelBinding {
                            role,
                            provider_id: ProviderKind::Ollama.id().into(),
                            model_id: model_id.into(),
                            pricing: ModelPricing::LocalZeroCost,
                        },
                    )
                })
                .collect(),
        }
    }

    pub fn binding(&self, role: ResearchPhaseRole) -> Result<&PhaseModelBinding> {
        self.bindings
            .get(&role)
            .filter(|binding| binding.role == role)
            .ok_or_else(|| invalid("Every research role requires its own model binding."))
    }

    pub fn validate(&self, budget: &ResearchBudget) -> Result<()> {
        for role in ResearchPhaseRole::ALL {
            budget.check_charge(self.binding(role)?, ResearchUsage::default())?;
        }
        Ok(())
    }
}

/// Incremental usage for one charge. The host accounts for elapsed wall time
/// once across concurrent work and supplies provider-reported token usage.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResearchUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub tool_calls: u32,
    pub experiments: u32,
    pub elapsed_seconds: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CostLedgerEntry {
    pub role: ResearchPhaseRole,
    pub provider_id: String,
    pub model_id: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub estimated_cost_usd: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ResearchBudget {
    pub max_tokens: u64,
    pub max_wall_clock_seconds: u64,
    pub max_tool_calls: u32,
    pub max_experiments: u32,
    pub max_cost_usd: Option<f64>,
    pub hosted_cost_approved: bool,
    pub tokens_used: u64,
    pub tool_calls_used: u32,
    pub experiments_used: u32,
    pub elapsed_seconds: u64,
    pub estimated_cost_usd: f64,
    pub cost_entries: Vec<CostLedgerEntry>,
}

impl ResearchBudget {
    /// Check estimated usage before dispatch. The host reserves capacity for overlapping calls.
    pub fn check_charge(&self, binding: &PhaseModelBinding, usage: ResearchUsage) -> Result<()> {
        self.checked_cost(binding, usage).map(drop)
    }

    /// Apply all usage and its ledger entry only after every limit passes.
    pub fn charge(&mut self, binding: &PhaseModelBinding, usage: ResearchUsage) -> Result<()> {
        let cost = self.checked_cost(binding, usage)?;
        self.cost_entries.push(CostLedgerEntry {
            role: binding.role,
            provider_id: binding.provider_id.clone(),
            model_id: binding.model_id.clone(),
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            estimated_cost_usd: cost,
        });
        self.tokens_used += usage.input_tokens + usage.output_tokens;
        self.tool_calls_used += usage.tool_calls;
        self.experiments_used += usage.experiments;
        self.elapsed_seconds += usage.elapsed_seconds;
        self.estimated_cost_usd += cost;
        Ok(())
    }

    fn checked_cost(&self, binding: &PhaseModelBinding, usage: ResearchUsage) -> Result<f64> {
        let cost = binding.price(self, usage)?;
        if self
            .tokens_used
            .checked_add(usage.input_tokens)
            .and_then(|total| total.checked_add(usage.output_tokens))
            .is_none_or(|total| total > self.max_tokens)
            || self
                .tool_calls_used
                .checked_add(usage.tool_calls)
                .is_none_or(|total| total > self.max_tool_calls)
            || self
                .experiments_used
                .checked_add(usage.experiments)
                .is_none_or(|total| total > self.max_experiments)
            || self
                .elapsed_seconds
                .checked_add(usage.elapsed_seconds)
                .is_none_or(|total| total > self.max_wall_clock_seconds)
        {
            return Err(budget_exceeded("The research usage limit was exceeded."));
        }

        let total = self.estimated_cost_usd + cost;
        if !valid_usd(self.estimated_cost_usd)
            || !valid_usd(total)
            || (cost > 0.0 && total == self.estimated_cost_usd)
            || self
                .max_cost_usd
                .is_some_and(|cap| !valid_usd(cap) || total > cap)
        {
            return Err(budget_exceeded(
                "The research USD limit was exceeded or invalid.",
            ));
        }
        Ok(cost)
    }
}

fn valid_usd(value: f64) -> bool {
    value.is_finite() && value >= 0.0
}

fn estimate_cost(usage: ResearchUsage, input_usd: f64, output_usd: f64) -> Result<f64> {
    const PER_MILLION: f64 = 1_000_000.0;
    let (input, output) = (usage.input_tokens as f64, usage.output_tokens as f64);
    let weighted = input.mul_add(input_usd, output * output_usd);
    let cost = if weighted.is_finite() {
        weighted / PER_MILLION
    } else {
        (input / PER_MILLION).mul_add(input_usd, (output / PER_MILLION) * output_usd)
    };
    if cost == 0.0 && (input > 0.0 && input_usd > 0.0 || output > 0.0 && output_usd > 0.0) {
        return Err(budget_exceeded(
            "The research cost is too small to account for.",
        ));
    }
    Ok(cost)
}

fn budget_exceeded(message: &'static str) -> EngineError {
    EngineError::new("budget_exceeded", message)
}

fn unknown_cost() -> EngineError {
    EngineError::new(
        "unknown_model_cost",
        "Hosted model cost is unknown and cannot be assumed free.",
    )
}
