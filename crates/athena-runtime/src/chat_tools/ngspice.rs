//! Approved, fixed-topology RC measurements for a project-scoped tool registry.
use super::{approval::ApprovalBroker, Artifact, Call, Output, Scope, Tool};
use athena_core::{EngineError, ToolDefinition};
use athena_tooling::engineering_rc::{
    self, RcAnalysisInput, AC_POINTS_PER_DECADE_BOUNDS, CAPACITANCE_FARADS_BOUNDS,
    RESISTANCE_OHMS_BOUNDS, STEP_VOLTAGE_V_BOUNDS, TRANSIENT_POINTS_BOUNDS,
};
use serde_json::{json, Value};
use std::{fmt::Write, sync::Arc};

pub const NAME: &str = "ngspice_rc_analysis";

pub struct NgspiceRcTool {
    pub approve: Arc<dyn ApprovalBroker>,
}

pub fn tools(approval: Arc<dyn ApprovalBroker>) -> Vec<Box<dyn Tool>> {
    if engineering_rc::ngspice_available() {
        vec![Box::new(NgspiceRcTool { approve: approval })]
    } else {
        Vec::new()
    }
}

pub fn definition() -> ToolDefinition {
    let defaults = RcAnalysisInput::default();
    ToolDefinition {
        name: NAME.into(),
        description: "Measure the frequency sweep, cutoff, and transient step response of an RC low-pass filter using local ngspice. Requires operator approval and saves JSON, SVG, and sweep CSV editions.".into(),
        parameters: json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["resistance_ohms", "capacitance_farads"],
            "properties": {
                "resistance_ohms": {"type":"number","minimum":RESISTANCE_OHMS_BOUNDS.start(),"maximum":RESISTANCE_OHMS_BOUNDS.end()},
                "capacitance_farads": {"type":"number","minimum":CAPACITANCE_FARADS_BOUNDS.start(),"maximum":CAPACITANCE_FARADS_BOUNDS.end()},
                "step_voltage_v": {"type":"number","minimum":STEP_VOLTAGE_V_BOUNDS.start(),"maximum":STEP_VOLTAGE_V_BOUNDS.end(),"default":defaults.step_voltage_v},
                "ac_points_per_decade": {"type":"integer","minimum":AC_POINTS_PER_DECADE_BOUNDS.start(),"maximum":AC_POINTS_PER_DECADE_BOUNDS.end(),"default":defaults.ac_points_per_decade},
                "transient_points": {"type":"integer","minimum":TRANSIENT_POINTS_BOUNDS.start(),"maximum":TRANSIENT_POINTS_BOUNDS.end(),"default":defaults.transient_points}
            }
        }),
    }
}

pub fn parameters(arguments: &Value) -> Result<RcAnalysisInput, EngineError> {
    let invalid = || {
        EngineError::new(
            "invalid_rc_parameters",
            "Provide RC parameters in ohms, farads and volts using the inspected tool schema.",
        )
    };
    if !arguments.is_object() {
        return Err(invalid());
    }
    let input: RcAnalysisInput =
        serde_json::from_value(arguments.clone()).map_err(|_| invalid())?;
    input.validate()?;
    Ok(input)
}

impl Tool for NgspiceRcTool {
    fn definition(&self) -> ToolDefinition {
        definition()
    }

    fn call<'a>(&'a self, arguments: &'a Value, scope: Scope<'a>) -> Call<'a> {
        Box::pin(async move {
            let input = parameters(arguments)?;
            scope.check_approval_scope(&*self.approve)?;
            scope.approve(
                &*self.approve, NAME, arguments, json!(input),
                format!("Run local ngspice for this RC low-pass filter and save the JSON report, SVG plot, and sweep CSV in project {}?\n\n{}", scope.project, json!(input)),
            ).await?;
            scope.check_approval_scope(&*self.approve)?;
            let sim = engineering_rc::simulate_rc_filter(input, true, scope.cancel.clone()).await?;
            scope.check_approval_scope(&*self.approve)?;

            let mut csv = String::from("frequency_hz,gain_v_per_v,phase_deg\n");
            for sample in &sim.ac_samples {
                writeln!(
                    csv,
                    "{},{},{}",
                    sample.frequency_hz, sample.gain_v_per_v, sample.phase_deg
                )
                .expect("writing to a String");
            }
            let report = serde_json::to_vec(&sim).map_err(|_| {
                EngineError::new("ngspice_invalid_result", "Cannot encode the RC simulation.")
            })?;
            Ok(Output {
                result: json!({
                    "measured_cutoff_hz": sim.measured_cutoff_hz,
                    "measured_tau_s": sim.measured_tau_s,
                    "measured_rise_time_s": sim.measured_rise_time_s,
                    "outputFiles": ["rc_simulation.json", "rc_response.svg", "rc_sweep.csv"]
                }),
                artifacts: [
                    ("rc_simulation.json", "application/json", report),
                    (
                        "rc_response.svg",
                        "image/svg+xml",
                        engineering_rc::render_rc_svg(&sim).into_bytes(),
                    ),
                    ("rc_sweep.csv", "text/csv", csv.into_bytes()),
                ]
                .into_iter()
                .map(|(name, media_type, bytes)| Artifact {
                    name: name.into(),
                    media_type,
                    bytes,
                })
                .collect(),
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ngspice_arguments_enforce_the_inspected_schema() {
        let required = json!({"resistance_ohms": 1000, "capacitance_farads": 1e-6});
        let defaults = parameters(&required).unwrap();
        let schema = definition().parameters;
        assert_eq!(
            schema["properties"]["step_voltage_v"]["default"],
            defaults.step_voltage_v
        );
        assert_eq!(
            schema["properties"]["ac_points_per_decade"]["default"],
            defaults.ac_points_per_decade
        );
        assert_eq!(
            schema["properties"]["transient_points"]["default"],
            defaults.transient_points
        );
        for (field, value) in [
            ("netlist", json!(".end")),
            ("step_voltage_v", Value::Null),
            ("transient_points", json!(100.5)),
            ("ac_points_per_decade", json!(0)),
            ("resistance_ohms", json!("1000")),
            ("capacitance_farads", json!(-1)),
        ] {
            let mut input = required.clone();
            input[field] = value;
            assert_eq!(
                parameters(&input).unwrap_err().code,
                "invalid_rc_parameters"
            );
        }
        for invalid in [
            json!({}),
            json!({"resistance_ohms":1000}),
            json!([1000, 1e-6]),
        ] {
            assert!(parameters(&invalid).is_err());
        }
    }
}
