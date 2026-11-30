use super::*;
use athena_storage::{BotDraft, BotRole};
use std::{path::Path, sync::Arc};

fn fixture() -> (tempfile::TempDir, Arc<NativeHost>) {
    let directory = tempfile::tempdir().unwrap();
    let helper = cfg!(windows).then(|| {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../runtime/windows-private-storage.exe")
    });
    let host = NativeHost::open(
        &directory.path().join("private/test.sqlite"),
        helper,
        "http://127.0.0.1:11434",
    )
    .unwrap();
    host.store.create_project("p", "Project").unwrap();
    host.store.create_session("p", "s", "Research").unwrap();
    host.store.ensure_default_team("p").unwrap();
    (directory, host)
}

fn input(lead: Option<&str>, delegates: &[&str]) -> Scope {
    let pin = |id: &str| MemberInput {
        bot_id: id.into(),
        revision: 1,
    };
    Scope {
        lead: lead.map(pin),
        members: delegates.iter().map(|id| pin(id)).collect(),
        allow_delegation: !delegates.is_empty(),
        timeout_seconds: 7,
        max_tokens: 512,
        cost_limit: CostLimit::LocalOnly,
        attachment: None,
    }
}

#[test]
fn direct_research_requires_its_owner_and_persists_the_actual_lead() {
    let (_temp, host) = fixture();
    host.store
        .open_bot_session("p", "data-analyst", 1, "direct")
        .unwrap();
    for other in [
        None,
        Some(input(None, &[])),
        Some(input(Some("paper-explorer"), &[])),
    ] {
        assert_eq!(
            host.research_scope("p", "direct", other.as_ref())
                .err()
                .unwrap()
                .code,
            "wrong_session_actor"
        );
    }
    let scoped = host
        .research_scope("p", "direct", Some(&input(Some("data-analyst"), &[])))
        .unwrap();
    assert!(scoped.delegate("paper-explorer").is_none());
    assert_eq!(
        scoped
            .require_actor("research-verifier", None)
            .unwrap_err()
            .code,
        "research_scope"
    );
    let event = scoped
        .begin_run(&host.store, "p", "direct", "run", "Analyze this CSV")
        .unwrap();
    assert_eq!(event.bot_id, "data-analyst");
    assert_ne!(event.task_id, event.run_id);
    host.store
        .journal()
        .complete(
            "direct",
            "run",
            &[],
            &serde_json::json!({"summary":"Measured"}),
        )
        .unwrap();
    let receipt = host.store.bot_run("p", "direct", "run").unwrap();
    assert_eq!(receipt.bot_revision, 1);
    assert_eq!(receipt.state, "run.completed");
}

#[test]
fn changed_delegates_and_wider_legacy_budgets_cannot_expand_a_scoped_run() {
    let (_temp, host) = fixture();
    let scoped = host
        .research_scope("p", "s", Some(&input(None, &["data-analyst"])))
        .unwrap();
    assert!(scoped.require_actor("chief", Some(1)).is_ok());
    assert!(scoped.require_actor("data-analyst", Some(1)).is_ok());
    assert!(scoped.require_actor("data-analyst", Some(2)).is_err());
    assert!(scoped.require_actor("engineering-bot", None).is_err());
    assert_eq!(
        scoped
            .for_inference(&host, Some(600), Some(32_768), 300)
            .unwrap()
            .timeout,
        Duration::from_secs(7)
    );
    host.store
        .revise_bot(
            "p",
            "data-analyst",
            1,
            BotDraft {
                name: "Revised",
                role: BotRole::Worker,
                instructions: "",
                enabled: true,
            },
        )
        .unwrap();
    assert_eq!(
        scoped.recheck(&host, "p", "s").unwrap_err().code,
        "bot_revision_changed"
    );
    let mut inconsistent = input(None, &["data-analyst"]);
    inconsistent.allow_delegation = false;
    assert_eq!(
        host.research_scope("p", "s", Some(&inconsistent))
            .err()
            .unwrap()
            .code,
        "research_scope"
    );
    let earlier = host.research_scope("p", "s", None).unwrap();
    assert!(earlier.delegate("data-analyst").is_none());
    assert_eq!(
        earlier
            .for_inference(&host, None, None, 300)
            .unwrap()
            .timeout,
        Duration::from_secs(300)
    );
    assert_eq!(
        scoped.for_inference(&host, None, None, 1).unwrap().timeout,
        Duration::from_secs(7)
    );
    assert!(earlier.require_actor("research-verifier", Some(1)).is_ok());
    assert_eq!(host.store.journal().last_seq("s").unwrap(), 0);
}

#[test]
fn a_cancelled_publication_rolls_back_all_staged_editions() {
    use athena_storage::publication::Publication;
    let (_temp, host) = fixture();
    let names = ["draft.tex", "manuscript.pdf"];
    let group = [
        Publication {
            name: names[0],
            media_type: "application/x-tex",
            bytes: b"test",
        },
        Publication {
            name: names[1],
            media_type: "application/pdf",
            bytes: b"%PDF-test",
        },
    ];
    let error = host
        .store
        .publish_bundle_checked("p", None, &group, || {
            Err(EngineError::new("cancelled", "Stopped."))
        })
        .unwrap_err();
    assert_eq!(error.code, "cancelled");
    for name in names {
        assert_eq!(
            host.store.publication("p", name, 1).unwrap_err().code,
            "publication_not_found"
        );
    }
}
