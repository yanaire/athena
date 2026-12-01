use async_trait::async_trait;
use athena_core::{EngineError, ModelDelta, ModelRequest, Provider, TurnEnd};
use athena_runtime::{
    run_bot, run_bot_isolated, run_project, BotRunInput, CancellationToken, Limits, RunInput,
};
use athena_storage::{
    extensions::{ExtensionChange, SkillRole},
    BotDispatch, BotDraft, BotRole, DesktopStore,
};
use serde_json::{json, Value};
use std::sync::Mutex;

#[derive(Default)]
struct Capture(Mutex<Vec<ModelRequest>>);

#[async_trait]
impl Provider for Capture {
    fn id(&self) -> &str {
        "fixture"
    }

    async fn stream(
        &self,
        request: &ModelRequest,
        emit: &mut (dyn FnMut(ModelDelta) -> Result<(), EngineError> + Send),
    ) -> Result<TurnEnd, EngineError> {
        self.0.lock().unwrap().push(request.clone());
        emit(ModelDelta::Text("Done".into()))?;
        Ok(TurnEnd {
            tool_calls: vec![],
            usage: Default::default(),
        })
    }
}

#[tokio::test]
async fn project_and_directed_runs_load_explicit_skills_without_changing_grants_or_isolated_context(
) {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("private/study.db");
    let store = DesktopStore::open(&db, None).unwrap();
    store.create_project("study", "Study").unwrap();
    store.create_project("other", "Other").unwrap();
    store.create_session("study", "chat", "Chat").unwrap();
    let fixture = Capture::default();
    let cancel = CancellationToken::new();

    let mut events = Vec::new();
    run_project(
        &store,
        "study",
        &fixture,
        RunInput {
            session: "chat",
            run: "chief",
            model: "fixture",
            prompt: "Inspect with $athena-data-quality",
        },
        &Limits {
            tools_enabled: false,
            ..Limits::default()
        },
        cancel.clone(),
        |event| {
            if event.kind == "run.started" {
                store
                    .change_extensions(
                        "study",
                        ExtensionChange::SkillEnabled {
                            id: "athena-data-quality",
                            enabled: false,
                        },
                        Some(0),
                    )
                    .unwrap();
            }
            events.push(event.clone());
        },
    )
    .await
    .unwrap();
    let receipt = &events
        .iter()
        .find(|event| event.kind == "skill.loaded")
        .unwrap()
        .payload;
    assert_eq!(receipt["role"], "parent");
    assert_eq!(receipt["status"], "limited");
    assert_eq!(receipt["missingCapabilities"], json!(["read"]));
    assert_eq!(receipt["effectiveCapabilities"], json!([]));
    let pin = receipt["pinRevision"].as_str().unwrap();
    assert!(store
        .load_skill(
            "study",
            "athena-data-quality",
            Some(pin),
            SkillRole::Parent,
            &[],
            false
        )
        .is_ok());
    assert_eq!(
        store
            .load_skill(
                "study",
                "athena-data-quality",
                None,
                SkillRole::Parent,
                &[],
                false
            )
            .err()
            .unwrap()
            .code,
        "skill_not_enabled"
    );

    store
        .create_bot(
            "study",
            "worker",
            BotDraft {
                name: "Worker",
                role: BotRole::Worker,
                instructions: "",
                enabled: true,
            },
        )
        .unwrap();
    for (task, run, isolated) in [
        ("directed", "worker-run", false),
        ("isolated", "isolated-run", true),
    ] {
        store
            .dispatch_bot(BotDispatch {
                project: "study",
                session: "chat",
                bot: "worker",
                task,
                body: "Use $athena-research-intake",
                source_run: None,
            })
            .unwrap();
        let input = BotRunInput {
            project: "study",
            session: "chat",
            run,
            task,
            model: "fixture",
        };
        if isolated {
            run_bot_isolated(
                &store,
                &fixture,
                input,
                &Limits::default(),
                cancel.clone(),
                |_| {},
            )
            .await
            .unwrap();
        } else {
            run_bot(
                &store,
                &fixture,
                input,
                &Limits::default(),
                cancel.clone(),
                |_| {},
            )
            .await
            .unwrap();
        }
    }
    let requests = fixture.0.lock().unwrap();
    assert!(requests[0]
        .messages
        .last()
        .unwrap()
        .content
        .contains("Skill guidance:"));
    assert!(requests[0].tools.is_empty());
    assert!(requests[1]
        .messages
        .last()
        .unwrap()
        .content
        .contains("Skill guidance:"));
    assert_eq!(requests[1].tools.len(), 1);
    assert_eq!(requests[1].tools[0].name, "descriptive_stats");
    assert_eq!(
        requests[2].messages.last().unwrap().content,
        "Use $athena-research-intake"
    );
    let persisted = DesktopStore::open_existing(&db).unwrap();
    let snapshot: Value =
        serde_json::to_value(persisted.extension_snapshot("study").unwrap()).unwrap();
    assert_eq!(snapshot["skillUses"].as_array().unwrap().len(), 2);
    assert_eq!(snapshot["skillUses"][1]["role"], "child");
    assert_eq!(snapshot["skillUses"][1]["taskId"], "directed");
    let other = serde_json::to_value(persisted.extension_snapshot("other").unwrap()).unwrap();
    assert_eq!(other["skillUses"], json!([]));
}

#[tokio::test]
async fn project_memory_is_private_chief_context_not_chat_history() {
    let temp = tempfile::tempdir().unwrap();
    let store = DesktopStore::open(&temp.path().join("private/work.db"), None).unwrap();
    store.create_project("p", "Project").unwrap();
    store.create_session("p", "s", "Conversation").unwrap();
    store
        .change_knowledge(
            "p",
            "s",
            None,
            athena_storage::knowledge::KnowledgeChange::Memory {
                expected: String::new(),
                body: "operator-private-setting".into(),
            },
        )
        .unwrap();
    let fixture = Capture::default();
    let mut journal = Vec::new();
    run_project(
        &store,
        "p",
        &fixture,
        RunInput {
            session: "s",
            run: "r",
            model: "m",
            prompt: "Hello",
        },
        &Limits::default(),
        CancellationToken::new(),
        |event| journal.push(event.clone()),
    )
    .await
    .unwrap();
    let requests = fixture.0.lock().unwrap();
    assert!(requests[0]
        .messages
        .iter()
        .any(|message| message.content.contains("operator-private-setting")));
    assert!(!serde_json::to_string(&journal)
        .unwrap()
        .contains("operator-private-setting"));
    assert!(
        !serde_json::to_string(&store.journal().history_bounded("s", 65536).unwrap())
            .unwrap()
            .contains("operator-private-setting")
    );
}
