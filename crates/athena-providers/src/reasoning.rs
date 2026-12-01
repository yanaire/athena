use std::str::FromStr;

use athena_core::EngineError;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReasoningEffort {
    Off,
    On,
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}

impl ReasoningEffort {
    pub(crate) const ALL: [Self; 8] = [
        Self::Off,
        Self::On,
        Self::Minimal,
        Self::Low,
        Self::Medium,
        Self::High,
        Self::Xhigh,
        Self::Max,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::On => "on",
            Self::Minimal => "minimal",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Xhigh => "xhigh",
            Self::Max => "max",
        }
    }

    pub(crate) fn openai(self) -> &'static str {
        match self {
            Self::Off => "none",
            effort => effort.as_str(),
        }
    }

    pub(crate) fn ollama(self) -> Value {
        match self {
            Self::Off => json!(false),
            Self::On => json!(true),
            effort => json!(effort.as_str()),
        }
    }
}

impl FromStr for ReasoningEffort {
    type Err = EngineError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|effort| effort.as_str() == value)
            .ok_or_else(|| {
                EngineError::new("invalid_reasoning_effort", "Unknown reasoning effort.")
            })
    }
}

pub(crate) fn for_model(
    setting: &Option<(String, ReasoningEffort)>,
    model: &str,
) -> Option<ReasoningEffort> {
    setting
        .as_ref()
        .filter(|(selected, _)| selected == model)
        .map(|(_, effort)| *effort)
}

pub(crate) fn unsupported() -> EngineError {
    EngineError::new(
        "unsupported_reasoning_effort",
        "The selected model does not support this reasoning level.",
    )
}

pub(crate) fn reported_levels(value: &Value) -> Vec<ReasoningEffort> {
    ReasoningEffort::ALL
        .into_iter()
        .filter(|effort| {
            value
                .as_array()
                .is_some_and(|levels| levels.iter().any(|level| level == effort.openai()))
        })
        .collect()
}

pub(crate) fn openai_capabilities(
    caps: &mut crate::CompatibleCapabilities,
    model: &str,
    responses: bool,
) {
    use ReasoningEffort::*;
    // This allowlist applies to the official API only. Azure deployment names and
    // compatible endpoints cannot attest to the underlying model from their IDs.
    // https://developers.openai.com/api/docs/guides/reasoning
    let (levels, tools, context): (&[ReasoningEffort], bool, Option<u64>) = match model {
        "gpt-6.2-astra" | "gpt-6.2-sol" | "gpt-6-astra" | "gpt-6.1-sol" => {
            (&[Low, Medium, High, Xhigh, Max], responses, Some(1_050_000))
        }
        "gpt-6.1-terra" | "gpt-6-luna" | "gpt-6-sol" | "gpt-5.6" | "gpt-5.6-sol"
        | "gpt-5.6-terra" => (
            &[Off, Low, Medium, High, Xhigh, Max],
            responses,
            Some(1_050_000),
        ),
        "gpt-5.5" | "gpt-5.5-2026-04-23" => {
            (&[Off, Low, Medium, High, Xhigh], responses, Some(1_050_000))
        }
        "gpt-5.4" | "gpt-5.4-2026-03-05" => {
            (&[Off, Low, Medium, High, Xhigh], true, Some(1_050_000))
        }
        "gpt-5.2" | "gpt-5.2-2025-12-11" => (&[Off, Low, Medium, High, Xhigh], true, Some(400_000)),
        "gpt-5.1" => (&[Off, Low, Medium, High], true, None),
        "gpt-5" | "gpt-5-mini" | "gpt-5-nano" => (&[Minimal, Low, Medium, High], true, None),
        "o3" | "o4-mini" => (&[Low, Medium, High], true, None),
        "gpt-4.1" | "gpt-4.1-mini" | "gpt-4.1-nano" | "gpt-4o" | "gpt-4o-mini" => (&[], true, None),
        _ => {
            // https://developers.openai.com/api/docs/models/gpt-5.6-luna
            if model == "gpt-5.6-luna" {
                caps.attest_image_input();
            }
            return;
        }
    };
    caps.attest_tools(tools);
    caps.adapter.set_reasoning_efforts(levels.to_vec());
    caps.adapter.model_context_window = context;
    // https://developers.openai.com/api/docs/models/all
    caps.attest_image_input();
}
