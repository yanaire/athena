//! Test the Rust host's actual worker, runtime requests, approval and thread DB.
#[path = "support/chat.rs"]
mod support;
use anyhow::Result;
use serde_json::json;
use support::{offline, send, until};
use t3_server::{NativeHost, Options, athena::connect_research};

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn native_thread_research_approval_and_resume() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let state = temp.path().join("profile");
    let project = NativeHost::default_project(&state)?;
    let opts = Options::new(project, state);
    let host = NativeHost::start(opts.clone()).await?;
    let ui = host.workspace();
    let id = ui.initial()["bootstrapThreadId"]
        .as_str()
        .unwrap()
        .to_owned();
    offline(
        &ui,
        std::path::Path::new(env!("CARGO_BIN_EXE_athena-offline-peer")),
    )
    .await?;
    let view = connect_research(ui.clone(), &id).await?;
    for (n, (text, decision, answer)) in [
        ("안녕", None, "일반 대화"),
        ("승인 범위 확인", None, "다른 대화 차단"),
        ("필터 설계", Some("decline"), "실행 거절"),
        (
            "필터 설계를 다시 요청할게",
            Some("accept"),
            "회로 시뮬레이션 완료",
        ),
        ("이전 결과를 다시 봐 줘", None, "이전 측정 확인"),
    ]
    .into_iter()
    .enumerate()
    {
        send(&ui,&id,json!({"type":"message.dispatch","text":text,"messageId":uuid::Uuid::new_v4().to_string(),"attachments":[],
            "modelSelection":{"instanceId":"local-fixture","model":"test-model"},"dispatchMode":{"type":"start_immediately"}})).await?;
        if let Some(decision) = decision {
            let waiting = until(&ui, &id, n, "waiting").await?;
            let req = waiting["runtimeRequests"]
                .as_array()
                .unwrap()
                .last()
                .unwrap();
            assert_eq!(req["kind"], "athena");
            assert!(view.outputs().await?.outputs.is_empty());
            send(
                &ui,
                &id,
                json!({"type":"runtime-request.respond","requestId":req["id"],"decision":decision}),
            )
            .await?;
        }
        let p = until(&ui, &id, n, "completed").await?;
        assert_eq!(
            p["messages"].as_array().unwrap().last().unwrap()["text"],
            answer
        );
        let index = view.outputs().await?;
        if n < 3 {
            assert!(index.outputs.is_empty());
        } else {
            let study = index.study.as_ref().unwrap();
            assert_eq!(study.experiments, 1);
            assert_eq!(study.findings.len(), 1);
            assert!(
                index
                    .outputs
                    .iter()
                    .any(|r| r.name == "rc_measurements.json")
            );
        }
    }
    let before = view.outputs().await?;
    drop(view);
    drop(ui);
    host.stop().await?;
    let reopened = NativeHost::start(opts).await?;
    let index = connect_research(reopened.workspace(), &id)
        .await?
        .outputs()
        .await?;
    assert_eq!(before, index);
    reopened.stop().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn claude_uses_the_same_approvals_and_results_only_in_normal_local_chat() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let state = temp.path().join("profile");
    let project = NativeHost::default_project(&state)?;
    let host = NativeHost::start(Options::new(project, state)).await?;
    let ui = host.workspace();
    let id = ui.initial()["bootstrapThreadId"]
        .as_str()
        .unwrap()
        .to_owned();
    ui.call(
        "server.updateSettings",
        json!({"patch":{},"providerInstanceMutation":{
            "operation":"create","instanceId":"claude-fixture","instance":{
              "driver":"claudeAgent","environment":[],"config":{
                "binaryPath":env!("CARGO_BIN_EXE_athena-offline-peer"),"customModels":["test-model"]
              }
            }
        }}),
    )
    .await?;
    let view = connect_research(ui.clone(), &id).await?;
    for (n, (mode, text, decision, reply)) in [
        ("plan", "시작 전에 계획을 보여 줘", None, "계획 모드"),
        ("default", "필터 설계", Some("decline"), "실행 거절"),
        (
            "default",
            "필터를 다시 설계해 줘",
            Some("accept"),
            "필터 측정 완료",
        ),
        ("default", "이전 결과를 확인해 줘", None, "기존 측정 확인"),
    ]
    .into_iter()
    .enumerate()
    {
        if n < 2 {
            send(
                &ui,
                &id,
                json!({"type":"thread.interaction-mode.set","interactionMode":mode}),
            )
            .await?;
        }
        send(&ui,&id,json!({"type":"message.dispatch","text":text,"messageId":uuid::Uuid::new_v4().to_string(),"attachments":[],
            "modelSelection":{"instanceId":"claude-fixture","model":"test-model"},"dispatchMode":{"type":"start_immediately"}})).await?;
        if let Some(decision) = decision {
            let waiting = until(&ui, &id, n, "waiting").await?;
            let req = waiting["runtimeRequests"]
                .as_array()
                .unwrap()
                .last()
                .unwrap();
            assert_eq!(req["kind"], "athena");
            assert!(view.outputs().await?.outputs.is_empty());
            send(
                &ui,
                &id,
                json!({"type":"runtime-request.respond","requestId":req["id"],"decision":decision}),
            )
            .await?;
        }
        let completed = until(&ui, &id, n, "completed").await?;
        assert_eq!(
            completed["messages"].as_array().unwrap().last().unwrap()["text"],
            reply
        );
        let proof = view.outputs().await?;
        if n < 2 {
            assert!(proof.outputs.is_empty());
        } else {
            assert_eq!(proof.study.unwrap().experiments, 1);
            assert_eq!(
                proof
                    .outputs
                    .iter()
                    .filter(|r| r.name == "rc_response.csv")
                    .count(),
                1
            );
        }
    }
    drop(view);
    drop(ui);
    host.stop().await?;
    Ok(())
}
