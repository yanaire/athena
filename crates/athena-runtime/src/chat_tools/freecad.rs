//! An approved FreeCAD operation usable by desktop and headless hosts.
use super::{approval::ApprovalBroker, Artifact, Call, Output, Scope, Tool};
use athena_core::{EngineError, ToolDefinition};
use athena_tooling::freecad;
use serde_json::{json, Value};
use std::sync::Arc;

pub fn tool(approval: Arc<dyn ApprovalBroker>) -> Box<dyn Tool> {
    Box::new(FreeCad(approval))
}

struct FreeCad(Arc<dyn ApprovalBroker>);

const NAME: &str = "freecad_create_model";

impl Tool for FreeCad {
    fn definition(&self) -> ToolDefinition {
        let position = |count| {
            json!({"type":"array","minItems":count,"maxItems":count,
                "items":{"type":"number","minimum":-1000,"maximum":1000}})
        };
        ToolDefinition {
            name: NAME.into(),
            description: "Create a new editable FreeCAD solid from connected rectangular stock boxes and round Z-axis through-holes. All sizes and positions are in millimetres. For an L-shaped bracket use a flat base box and an upright box sharing part of its top face. The operator must approve before FreeCAD runs. Verified FCStd, STEP and measurement JSON are saved in the current project.".into(),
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
            let model: freecad::Model =
                serde_json::from_value(arguments.clone()).map_err(|_| {
                    EngineError::new(
                        "invalid_cad_model",
                        "Provide stock boxes and circular through-holes in millimetres.",
                    )
                })?;
            freecad::validate_model(&model)?;
            let policy = freecad::process_policy(std::env::consts::OS);
            freecad::require_installation()?;
            scope.approve(
                self.0.as_ref(),
                NAME,
                arguments,
                json!({"processPolicy":policy}),
                format!(
                    "Run the local FreeCAD process and publish the verified solid in project {}?\n\nParameters (mm)\n{}\n\n{}",
                    scope.project, arguments, policy,
                ),
            ).await?;
            scope.check_active()?;
            scope
                .store
                .require_writable_session(scope.project, scope.session)?;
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
