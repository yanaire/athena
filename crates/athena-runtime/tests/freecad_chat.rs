use async_trait::async_trait;
use athena_core::{EngineError, ModelDelta, ModelRequest, Provider, Role, ToolCall, TurnEnd};
use athena_runtime::{
    chat_tools::{
        approval::{ApprovalBroker, ApprovalFuture, ApprovalRequest, Decision},
        freecad, Access,
    },
    run_project_with_tools, CancellationToken, Limits, RunInput,
};
use athena_storage::DesktopStore;
use serde_json::{json, Value};
use std::sync::Arc;

struct Approve {
    arguments: Value,
    decision: Decision,
}

impl ApprovalBroker for Approve {
    fn decide<'a>(&'a self, request: &'a ApprovalRequest) -> ApprovalFuture<'a> {
        Box::pin(async {
            assert_eq!(request.project, "study");
            assert_eq!(request.session, "work");
            assert_eq!(request.run, "bracket");
            assert_eq!(request.tool, "freecad_create_model");
            assert_eq!(request.arguments, self.arguments);
            Ok(self.decision)
        })
    }
}

struct Fixture(Value);

#[async_trait]
impl Provider for Fixture {
    fn id(&self) -> &str {
        "freecad-tool-fixture"
    }

    async fn stream(
        &self,
        request: &ModelRequest,
        emit: &mut (dyn FnMut(ModelDelta) -> Result<(), EngineError> + Send),
    ) -> Result<TurnEnd, EngineError> {
        if let Some(message) = request
            .messages
            .last()
            .filter(|message| message.role == Role::Tool)
        {
            let result: Value = serde_json::from_str(&message.content).unwrap();
            assert_eq!(
                result["verification"]["files"]["AthenaModel.step"]["throughHoleCount"],
                2
            );
            emit(ModelDelta::Text(
                "Verified two 4 mm through-holes in the bracket.".into(),
            ))?;
            return Ok(TurnEnd {
                tool_calls: vec![],
                usage: Default::default(),
            });
        }
        assert!(request
            .tools
            .iter()
            .any(|tool| tool.name == "freecad_create_model"));
        Ok(TurnEnd {
            tool_calls: vec![ToolCall {
                id: "build".into(),
                name: "freecad_create_model".into(),
                arguments: self.0.clone(),
            }],
            usage: Default::default(),
        })
    }
}

async fn run_fixture(decision: Decision) {
    let temp = tempfile::tempdir().unwrap();
    let store = DesktopStore::open(&temp.path().join("private/native.db"), None).unwrap();
    store.create_project("study", "Study").unwrap();
    store.create_session("study", "work", "Work").unwrap();
    let parameters = json!({
        "stock":[{"originMm":[0,0,0],"sizeMm":[40,20,3]}, {"originMm":[0,17,3],"sizeMm":[40,3,13]}],
        "holes":[{"centerMm":[10,10],"diameterMm":4}, {"centerMm":[30,10],"diameterMm":4}]
    });
    let tools = [freecad::tool(Arc::new(Approve {
        arguments: parameters.clone(),
        decision,
    }))];
    let mut events = Vec::new();
    let run = run_project_with_tools(
        Access {
            store: &store,
            project: "study",
            tools: &tools,
        },
        &Fixture(parameters),
        RunInput {
            session: "work",
            run: "bracket",
            model: "fixture",
            prompt: "Create an L bracket with two 4 mm base through-holes and 3 mm material.",
        },
        &Limits::default(),
        CancellationToken::new(),
        |event| events.push(event.clone()),
    )
    .await;
    if decision == Decision::Deny {
        assert_eq!(run.unwrap_err().code, "approval_declined");
        assert_eq!(
            store
                .publication("study", "AthenaModel.FCStd", 1)
                .unwrap_err()
                .code,
            "publication_not_found"
        );
        return;
    }
    run.unwrap();
    let event = events.last().unwrap();
    assert_eq!(event.kind, "run.completed");
    let (report, bytes) = store
        .publication("study", "AthenaModel-verification.json", 1)
        .unwrap();
    assert_eq!(report.run.as_deref(), Some("bracket"));
    let data: Value = serde_json::from_slice(&bytes).unwrap();
    let (document, _) = store.publication("study", "AthenaModel.FCStd", 1).unwrap();
    let (step, _) = store.publication("study", "AthenaModel.step", 1).unwrap();
    assert_eq!(data["documentSha256"], document.sha256);
    assert_eq!(data["stepSha256"], step.sha256);
    assert_eq!(
        data["verification"]["files"]["AthenaModel.FCStd"]["throughHoles"][0]["depthMm"],
        3.0
    );
}

#[tokio::test]
#[ignore = "requires a local FreeCAD installation"]
async fn publishes_real_cad_through_the_approved_chat_contract() {
    run_fixture(Decision::Deny).await;
    run_fixture(Decision::Approve).await;
}
