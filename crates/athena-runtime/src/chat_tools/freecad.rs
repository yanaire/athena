//! An approved FreeCAD operation usable by desktop and headless hosts.
use super::{approval::ApprovalBroker, Artifact, Call, Output, Scope, Tool};
use athena_core::{EngineError, ToolDefinition};
use athena_tooling::freecad::{self, Model, Stock, ThroughHole};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;

pub fn tool(approval: Arc<dyn ApprovalBroker>) -> Box<dyn Tool> {
    Box::new(FreeCad {
        approval,
        bracket: false,
    })
}

pub fn tools(approval: Arc<dyn ApprovalBroker>) -> [Box<dyn Tool>; 2] {
    [
        Box::new(FreeCad {
            approval: approval.clone(),
            bracket: true,
        }),
        tool(approval),
    ]
}

struct FreeCad {
    approval: Arc<dyn ApprovalBroker>,
    bracket: bool,
}

const MODEL: &str = "freecad_create_model";
const BRACKET: &str = "freecad_create_bracket";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Bracket {
    width_mm: f64,
    base_depth_mm: f64,
    wall_height_mm: f64,
    thickness_mm: f64,
    hole_diameter_mm: f64,
    hole_spacing_mm: Option<f64>,
    hole_offset_mm: Option<f64>,
}

impl Bracket {
    fn model(&self) -> Result<Model, EngineError> {
        let front_depth = self.base_depth_mm - self.thickness_mm;
        let y = self.hole_offset_mm.unwrap_or(front_depth / 2.0);
        let spacing = self.hole_spacing_mm.unwrap_or(self.width_mm / 2.0);
        let left = (self.width_mm - spacing) / 2.0;
        let clearance = self.hole_diameter_mm / 2.0 + 0.001;
        if left <= clearance
            || y <= clearance
            || front_depth - y <= clearance
            || spacing <= clearance * 2.0
        {
            return Err(EngineError::new(
                "invalid_cad_model",
                "Fit two separate holes within the flat base, clear of the upright.",
            ));
        }
        Ok(Model {
            stock: vec![
                Stock {
                    origin_mm: [0.0; 3],
                    size_mm: [self.width_mm, self.base_depth_mm, self.thickness_mm],
                },
                Stock {
                    origin_mm: [0.0, front_depth, self.thickness_mm],
                    size_mm: [self.width_mm, self.thickness_mm, self.wall_height_mm],
                },
            ],
            holes: [left, self.width_mm - left]
                .into_iter()
                .map(|x| ThroughHole {
                    center_mm: [x, y],
                    diameter_mm: self.hole_diameter_mm,
                })
                .collect(),
        })
    }
}

/// Parse and validate the same geometry before a host asks for approval and at dispatch.
pub fn validate_input(tool: &str, arguments: &Value) -> Result<Model, EngineError> {
    if !matches!(tool, MODEL | BRACKET) {
        return Err(EngineError::new(
            "invalid_cad_model",
            "Unknown CAD operation.",
        ));
    }
    let model = if tool == BRACKET {
        let bracket: Bracket = serde_json::from_value(arguments.clone()).map_err(|_| {
            EngineError::new(
                "invalid_cad_model",
                "Provide the L-bracket dimensions in millimetres.",
            )
        })?;
        bracket.model()?
    } else {
        serde_json::from_value(arguments.clone()).map_err(|_| {
            EngineError::new(
                "invalid_cad_model",
                "Provide stock boxes and circular through-holes in millimetres.",
            )
        })?
    };
    freecad::validate_model(&model)?;
    Ok(model)
}

impl Tool for FreeCad {
    fn definition(&self) -> ToolDefinition {
        if self.bracket {
            let dimension = |description| json!({"type":"number","minimum":0.1,"maximum":1000,"description":description});
            return ToolDefinition {
                name: BRACKET.into(),
                description: "Create and verify an editable FreeCAD L-bracket with exactly two symmetric Z-axis through-holes in the flat base. Use this tool for L-brackets. Values are millimetres. The operator must approve before FreeCAD runs.".into(),
                parameters: json!({"type":"object","additionalProperties":false,
                    "required":["widthMm","baseDepthMm","wallHeightMm","thicknessMm","holeDiameterMm"],
                    "properties":{
                        "widthMm":dimension("Width in X"),
                        "baseDepthMm":dimension("Total base depth in Y"),
                        "wallHeightMm":dimension("Upright height above the top of the base"),
                        "thicknessMm":dimension("Thickness of the base and upright"),
                        "holeDiameterMm":dimension("Diameter of each of the two holes"),
                        "holeSpacingMm":dimension("Optional distance between hole centers. Defaults to half the width."),
                        "holeOffsetMm":dimension("Optional distance from the front edge to the hole centerline. Defaults to halfway across the flat area.")
                    }
                }),
            };
        }
        let position = |count| {
            json!({"type":"array","minItems":count,"maxItems":count,
                "items":{"type":"number","minimum":-1000,"maximum":1000}})
        };
        ToolDefinition {
            name: MODEL.into(),
            description: "Create a custom editable FreeCAD solid from connected rectangular stock boxes and round Z-axis through-holes. All sizes and positions are in millimetres. Use freecad_create_bracket for a standard L-bracket. The operator must approve before FreeCAD runs. Verified FCStd, STEP and measurement JSON are saved in the current project.".into(),
            parameters: json!({
                "type":"object","required":["stock","holes"],"additionalProperties":false,
                "properties":{
                    "stock":{"type":"array","minItems":1,"maxItems":8,"items":{
                        "type":"object","required":["originMm","sizeMm"],"additionalProperties":false,
                        "properties":{"originMm":position(3),"sizeMm":{"type":"array","minItems":3,"maxItems":3,
                            "items":{"type":"number","minimum":0.1,"maximum":1000}}}}},
                    "holes":{"type":"array","maxItems":12,"items":{
                        "type":"object","required":["centerMm","diameterMm"],"additionalProperties":false,
                        "properties":{"centerMm":position(2),"diameterMm":{"type":"number","minimum":0.1,"maximum":1000}}}}
                }
            }),
        }
    }

    fn call<'a>(&'a self, arguments: &'a Value, scope: Scope<'a>) -> Call<'a> {
        Box::pin(async move {
            scope.check_active()?;
            scope
                .store
                .require_writable_session(scope.project, scope.session)?;
            let name = if self.bracket { BRACKET } else { MODEL };
            let model = validate_input(name, arguments)?;
            let policy = freecad::process_policy(std::env::consts::OS);
            freecad::require_installation()?;
            scope.approve(
                self.approval.as_ref(),
                name,
                arguments,
                json!({"processPolicy":policy, "model":model}),
                format!(
                    "Run the local FreeCAD process and publish the verified solid in project {}?\n\nParameters (mm)\n{}\n\n{}",
                    scope.project, json!(model), policy,
                ),
            ).await?;
            scope.check_approval_scope(self.approval.as_ref())?;
            let mut part = tokio::select! {
                biased;
                _ = tokio::time::sleep_until(scope.deadline) => return Err(EngineError::new("tool_timeout", "FreeCAD reached the run deadline.")),
                part = freecad::create_model(model, true, scope.cancel.clone()) => part?,
            };
            scope.check_active()?;
            scope
                .store
                .require_writable_session(scope.project, scope.session)?;
            part.report["runId"] = json!(scope.run);
            part.report["sessionId"] = json!(scope.session);
            part.report["projectId"] = json!(scope.project);
            let receipts = [
                (
                    "AthenaModel.FCStd",
                    "application/x-extension-fcstd",
                    part.document,
                ),
                ("AthenaModel.step", "model/step", part.step),
                (
                    "AthenaModel-verification.json",
                    "application/json",
                    part.report.to_string().into_bytes(),
                ),
            ];
            Ok(Output {
                result: json!({"verification":part.report["verification"],"operation":part.report["operation"],
                    "outputFiles":["AthenaModel.FCStd","AthenaModel.step","AthenaModel-verification.json"]}),
                artifacts: receipts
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
    fn bracket_derives_symmetric_holes_with_configurable_spacing_and_offset() {
        let mut bracket: Bracket = serde_json::from_value(json!({
            "widthMm":40,"baseDepthMm":20,"wallHeightMm":13,"thicknessMm":3,"holeDiameterMm":4
        }))
        .unwrap();
        let model = bracket.model().unwrap();
        assert_eq!(model.stock[1].origin_mm, [0.0, 17.0, 3.0]);
        assert_eq!(model.holes[0].center_mm, [10.0, 8.5]);
        assert_eq!(model.holes[1].center_mm, [30.0, 8.5]);
        bracket.hole_spacing_mm = Some(16.0);
        bracket.hole_offset_mm = Some(7.0);
        let model = bracket.model().unwrap();
        assert_eq!(model.holes[0].center_mm, [12.0, 7.0]);
        assert_eq!(model.holes[1].center_mm, [28.0, 7.0]);
        bracket.hole_spacing_mm = Some(2.0);
        assert_eq!(bracket.model().unwrap_err().code, "invalid_cad_model");
    }
}
