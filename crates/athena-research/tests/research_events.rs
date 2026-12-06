use athena_core::{
    research_events::{
        infer_surface_for_media_type, research_event_schema, ArtifactEditionRef, ResearchEvent,
        ResearchEventKind, SurfaceConnection, SurfaceTarget,
    },
    surface::VerificationState,
    Event,
};
use athena_research::autonomous::events::{replay_research_events, ResearchEventEmitter};
use athena_storage::{
    publication::{Publication, Receipt},
    DesktopStore,
};
use serde_json::json;
use std::sync::Mutex;
use tempfile::TempDir;

const PROJECT: &str = "lab";
const SESSION: &str = "study";
const RUN: &str = "execution";
const WORKER: &str = "reader-worker";
const JOURNAL_KIND: &str = "research.event";

fn edition(receipt: &Receipt) -> ArtifactEditionRef {
    ArtifactEditionRef {
        name: receipt.name.clone(),
        version: receipt.version,
        sha256: receipt.sha256.clone(),
        media_type: receipt.media_type.clone(),
        surface: infer_surface_for_media_type(&receipt.name, &receipt.media_type),
        verification_state: VerificationState::Published,
    }
}

fn artifact() -> ArtifactEditionRef {
    ArtifactEditionRef {
        name: "paper.pdf".into(),
        version: 1,
        sha256: "a".repeat(64),
        media_type: "application/pdf".into(),
        surface: SurfaceTarget::PaperReader,
        verification_state: VerificationState::Published,
    }
}

fn event(kind: ResearchEventKind) -> ResearchEvent {
    ResearchEvent {
        schema_version: 1,
        kind,
        project_id: PROJECT.into(),
        session_id: SESSION.into(),
        worker_id: WORKER.into(),
        execution_id: RUN.into(),
        timestamp_unix_ms: 100,
        artifact: None,
        follow_ai_target: None,
        payload: json!({}),
    }
}

fn artifact_event() -> ResearchEvent {
    let artifact = artifact();
    ResearchEvent {
        follow_ai_target: Some(SurfaceConnection::for_artifact(PROJECT, SESSION, &artifact)),
        artifact: Some(artifact),
        ..event(ResearchEventKind::EvidenceOpened)
    }
}

fn storage() -> (TempDir, DesktopStore) {
    let dir = tempfile::tempdir().unwrap();
    let store = DesktopStore::open(&dir.path().join("private/native.db"), None).unwrap();
    store.create_project(PROJECT, "Lab").unwrap();
    store.create_session(PROJECT, SESSION, "Study").unwrap();
    store.journal().begin_run(SESSION, RUN, "Study").unwrap();
    (dir, store)
}

fn publish_trace(store: &DesktopStore, bytes: &[u8]) -> Receipt {
    store
        .publish_run_tool_result(
            PROJECT,
            (SESSION, RUN),
            Publication {
                name: "trace.csv",
                media_type: "text/csv",
                bytes,
            },
            "test.trace",
            Default::default(),
            || Ok(()),
        )
        .unwrap()
        .0
}

#[test]
fn canonical_kinds_have_stable_wire_names_and_validate() {
    use ResearchEventKind::*;
    for (kind, name) in [
        (ResearchPlanned, "research.planned"),
        (ToolDiscovered, "tool.discovered"),
        (ApprovalRequested, "approval.requested"),
        (ToolStarted, "tool.started"),
        (ToolCompleted, "tool.completed"),
        (EvidenceOpened, "evidence.opened"),
        (ExperimentStarted, "experiment.started"),
        (ArtifactPublished, "artifact.published"),
        (VerificationCompleted, "verification.completed"),
        (ResearchPaused, "research.paused"),
        (ResearchCancelled, "research.cancelled"),
        (ResearchCompleted, "research.completed"),
    ] {
        let event = match kind {
            EvidenceOpened | ArtifactPublished | VerificationCompleted => ResearchEvent {
                kind,
                ..artifact_event()
            },
            _ => event(kind),
        };
        event.validate().unwrap();
        let wire = serde_json::to_value(&event).unwrap();
        assert_eq!(wire["kind"], name);
        assert_eq!(
            serde_json::from_value::<ResearchEvent>(wire).unwrap(),
            event
        );
    }
}

#[test]
fn event_wire_pins_scope_edition_verification_and_follow_ai_action() {
    let event = artifact_event();
    event.validate().unwrap();
    let wire = serde_json::to_value(&event).unwrap();
    let sha = "a".repeat(64);
    assert_eq!(
        wire,
        json!({
            "schemaVersion": 1,
            "kind": "evidence.opened",
            "projectId": PROJECT,
            "sessionId": SESSION,
            "workerId": WORKER,
            "executionId": RUN,
            "timestampUnixMs": 100,
            "artifact": {
                "name": "paper.pdf",
                "version": 1,
                "sha256": sha,
                "mediaType": "application/pdf",
                "surface": "paper_reader",
                "verificationState": "published"
            },
            "followAiTarget": {
                "target": "paper_reader",
                "projectId": PROJECT,
                "sessionId": SESSION,
                "artifactName": "paper.pdf",
                "artifactVersion": 1,
                "artifactSha256": sha,
                "followAiAction": "open_edition"
            },
            "payload": {}
        })
    );
    assert_eq!(
        serde_json::from_value::<ResearchEvent>(wire).unwrap(),
        event
    );

    let schema = serde_json::to_value(research_event_schema()).unwrap();
    assert_eq!(schema["title"], "ResearchEvent");
    for field in [
        "schemaVersion",
        "kind",
        "projectId",
        "sessionId",
        "workerId",
        "executionId",
        "timestampUnixMs",
        "artifact",
        "followAiTarget",
        "payload",
    ] {
        assert!(schema["properties"].get(field).is_some(), "{field}");
    }
}

#[test]
fn follow_ai_addresses_live_browser_and_plugin_instances() {
    for (target, action, id_field, id) in [
        (SurfaceTarget::Browser, "focus_tab", "browserTabId", "tab-1"),
        (
            SurfaceTarget::PluginSurface,
            "focus_plugin",
            "pluginId",
            "plugin-1",
        ),
    ] {
        let browser = target == SurfaceTarget::Browser;
        let mut event = ResearchEvent {
            follow_ai_target: Some(SurfaceConnection {
                target,
                project_id: PROJECT.into(),
                session_id: SESSION.into(),
                artifact_name: None,
                artifact_version: None,
                artifact_sha256: None,
                plugin_id: (!browser).then(|| id.into()),
                browser_tab_id: browser.then(|| id.into()),
                follow_ai_action: action.into(),
            }),
            ..event(ResearchEventKind::EvidenceOpened)
        };
        event.validate().unwrap();
        let wire = serde_json::to_value(&event).unwrap();
        assert_eq!(wire["followAiTarget"][id_field], id);
        assert_eq!(
            serde_json::from_value::<ResearchEvent>(wire).unwrap(),
            event
        );

        event.follow_ai_target.as_mut().unwrap().target = if browser {
            SurfaceTarget::PluginSurface
        } else {
            SurfaceTarget::Browser
        };
        assert!(event.validate().is_err());
    }
}

#[test]
fn infers_all_six_surface_targets_from_publication_metadata() {
    use SurfaceTarget::*;
    for (name, mime, target) in [
        ("paper.pdf", "application/pdf", PaperReader),
        ("record.nxml", "application/xml", PaperReader),
        ("article", "application/jats+xml", PaperReader),
        ("literature-page-01.json", "application/json", PaperReader),
        ("method.ipynb", "application/json", Notebook),
        ("page.html", "text/html", Browser),
        ("trace.csv", "text/csv", SignalViewer),
        ("signal_rms.json", "application/json", SignalViewer),
        ("emg.svg", "image/svg+xml", SignalViewer),
        (
            "tile",
            "application/vnd.athena.signal-envelope",
            SignalViewer,
        ),
        ("shape.step", "model/step", CadViewer),
        ("housing.FCStd", "application/octet-stream", CadViewer),
        ("housing.stl", "model/stl", CadViewer),
        ("plugin-snapshot.json", "application/json", PluginSurface),
        ("peak-fitter", "text/html;profile=mcp-app", PluginSurface),
    ] {
        assert_eq!(infer_surface_for_media_type(name, mime), target, "{name}");
    }
}

#[test]
fn rejects_invalid_scope_pins_and_synthetic_progress_at_any_depth() {
    let valid = serde_json::to_value(artifact_event()).unwrap();
    for (path, invalid) in [
        ("/schemaVersion", json!(2)),
        ("/projectId", json!(" ")),
        ("/sessionId", json!("")),
        ("/workerId", json!(" ")),
        ("/executionId", json!("")),
        ("/artifact/sha256", json!("bad digest")),
        ("/artifact/version", json!(0)),
        ("/followAiTarget", json!(null)),
        ("/followAiTarget/projectId", json!("another-project")),
        ("/followAiTarget/sessionId", json!("another-session")),
        ("/followAiTarget/artifactVersion", json!(2)),
        ("/followAiTarget/artifactSha256", json!("b".repeat(64))),
        ("/payload", json!({"progress": 42})),
        ("/payload", json!({"details": [{"syntheticProgress": 42}]})),
        ("/payload", json!({"details": {"progress_percent": 42}})),
        ("/payload", json!({"details": {"status": "42% complete"}})),
    ] {
        let mut wire = valid.clone();
        *wire.pointer_mut(path).unwrap() = invalid;
        let parsed = serde_json::from_value::<ResearchEvent>(wire);
        assert!(
            !parsed.is_ok_and(|event| event.validate().is_ok()),
            "{path}"
        );
    }

    let measured = ResearchEvent {
        payload: json!({"accuracyPercent": 92.5, "completedTrials": 3}),
        ..artifact_event()
    };
    measured.validate().unwrap();
}

#[test]
fn typed_emitters_write_the_canonical_event_kinds() {
    let (_dir, store) = storage();
    let imported = store
        .publish(PROJECT, "evidence.txt", "text/plain", None, b"Lab notes")
        .unwrap();
    let imported = edition(&imported);
    let edition = edition(&publish_trace(&store, b"time,voltage\n1,2\n"));
    let emitter = ResearchEventEmitter::new(&store, PROJECT, SESSION, WORKER, RUN, None).unwrap();
    assert!(emitter
        .emit_artifact_published(&imported, json!({}))
        .is_err());
    let data = json!({"completedTrials": 1});
    for (emitted, kind) in [
        (emitter.emit_planned(data.clone()), "research.planned"),
        (
            emitter.emit_tool_discovered(data.clone()),
            "tool.discovered",
        ),
        (
            emitter.emit_approval_requested(data.clone()),
            "approval.requested",
        ),
        (emitter.emit_tool_started(data.clone()), "tool.started"),
        (emitter.emit_tool_completed(data.clone()), "tool.completed"),
        (
            emitter.emit_evidence_opened(Some(&imported), None, data.clone()),
            "evidence.opened",
        ),
        (
            emitter.emit_experiment_started(data.clone()),
            "experiment.started",
        ),
        (
            emitter.emit_artifact_published(&edition, data.clone()),
            "artifact.published",
        ),
        (
            emitter.emit_verification_completed(Some(&edition), data.clone()),
            "verification.completed",
        ),
        (emitter.emit_paused(data.clone()), "research.paused"),
        (emitter.emit_cancelled(data.clone()), "research.cancelled"),
        (emitter.emit_completed(data.clone()), "research.completed"),
    ] {
        let emitted = emitted.unwrap();
        assert_eq!(emitted.kind, JOURNAL_KIND);
        assert_eq!(emitted.payload["kind"], kind);
        assert_eq!(emitted.payload["payload"], data);
    }
}

#[test]
fn only_verification_completed_can_attest_independently_verified_editions() {
    use ResearchEventKind::*;

    let (_dir, store) = storage();
    let edition = ArtifactEditionRef {
        verification_state: VerificationState::IndependentlyVerified,
        ..edition(&publish_trace(&store, b"time,voltage\n1,2\n"))
    };
    let emitter = ResearchEventEmitter::new(&store, PROJECT, SESSION, WORKER, RUN, None).unwrap();
    let before = store.journal().last_seq(SESSION).unwrap();
    for kind in [
        ResearchPlanned,
        ToolDiscovered,
        ApprovalRequested,
        ToolStarted,
        ToolCompleted,
        EvidenceOpened,
        ExperimentStarted,
        ArtifactPublished,
        ResearchPaused,
        ResearchCancelled,
        ResearchCompleted,
    ] {
        let error = emitter
            .emit(kind, Some(&edition), None, json!({}))
            .unwrap_err();
        assert_eq!(error.code, "unverified_state_claim", "{kind:?}");
        assert_eq!(
            error.message,
            "Only verification.completed events may attest IndependentlyVerified."
        );
    }
    assert_eq!(store.journal().last_seq(SESSION).unwrap(), before);

    emitter
        .emit_verification_completed(Some(&edition), json!({}))
        .unwrap();
    let replayed = replay_research_events(&store, PROJECT, SESSION, before).unwrap();
    assert_eq!(replayed.len(), 1);
    assert_eq!(replayed[0].kind, VerificationCompleted);
    assert_eq!(replayed[0].artifact.as_ref(), Some(&edition));
}

#[test]
fn live_events_are_committed_before_observation_and_replay_keeps_edition_and_order() {
    let (dir, store) = storage();
    let path = dir.path().join("private/native.db");
    let reader = DesktopStore::open_existing(&path).unwrap();
    let live = Mutex::new(Vec::new());
    let observe = |event: &Event| {
        let persisted = reader.journal().replay(SESSION, event.seq - 1).unwrap();
        assert_eq!(persisted.as_slice(), std::slice::from_ref(event));
        live.lock().unwrap().push(event.clone());
    };

    let old = publish_trace(&store, b"time,voltage\n1,2\n");
    let newest = publish_trace(&store, b"time,voltage\n2,3\n");
    assert_eq!((old.version, newest.version), (1, 2));
    assert_eq!(
        old.sha256,
        "f4862d807f5c22866b1a80e40ca18b377eef0eb6d8ca9ef41306118a3fe4c816"
    );
    assert_ne!(old.sha256, newest.sha256);

    let pinned = edition(&old);
    let uppercase_pin = ArtifactEditionRef {
        sha256: pinned.sha256.to_ascii_uppercase(),
        ..pinned.clone()
    };
    assert_ne!(uppercase_pin.sha256, pinned.sha256);
    let emitter =
        ResearchEventEmitter::new(&store, PROJECT, SESSION, WORKER, RUN, Some(&observe)).unwrap();
    let first = emitter
        .emit_artifact_published(&uppercase_pin, json!({}))
        .unwrap();
    let legacy = store
        .journal()
        .record_event(
            SESSION,
            RUN,
            "tool.completed",
            &json!({"existingEvent": true}),
        )
        .unwrap();
    store
        .journal()
        .complete(SESSION, RUN, &[], &json!({}))
        .unwrap();
    store
        .journal()
        .begin_study_resume(SESSION, "resume")
        .unwrap();
    let emitter =
        ResearchEventEmitter::new(&store, PROJECT, SESSION, WORKER, "resume", Some(&observe))
            .unwrap();
    assert!(emitter.emit_artifact_published(&pinned, json!({})).is_err());
    let second = emitter
        .emit_evidence_opened(Some(&pinned), None, json!({}))
        .unwrap();
    assert!(first.seq < legacy.seq && legacy.seq < second.seq);
    assert_eq!(live.into_inner().unwrap(), [first.clone(), second.clone()]);
    drop(reader);
    drop(store);

    let reopened = DesktopStore::open_existing(&path).unwrap();
    let (receipt, content) = reopened
        .publication(PROJECT, &old.name, old.version)
        .unwrap();
    assert_eq!(receipt, old);
    assert_eq!(content, b"time,voltage\n1,2\n");
    assert_eq!(
        reopened
            .latest_publication(PROJECT, &old.name)
            .unwrap()
            .unwrap()
            .0,
        newest
    );
    let raw: Vec<_> = reopened
        .journal()
        .replay(SESSION, 0)
        .unwrap()
        .into_iter()
        .filter(|event| event.kind == JOURNAL_KIND)
        .collect();
    assert_eq!(raw, [first.clone(), second.clone()]);
    let expected: Vec<ResearchEvent> = raw
        .iter()
        .map(|event| serde_json::from_value(event.payload.clone()).unwrap())
        .collect();
    assert_eq!(expected[0].kind, ResearchEventKind::ArtifactPublished);
    assert_eq!(expected[1].kind, ResearchEventKind::EvidenceOpened);
    for (event, run_id) in expected.iter().zip([RUN, "resume"]) {
        assert!(event.timestamp_unix_ms > 0);
        assert_eq!(event.project_id, PROJECT);
        assert_eq!(event.session_id, SESSION);
        assert_eq!(event.worker_id, WORKER);
        assert_eq!(event.execution_id, run_id);
        assert_eq!(event.artifact.as_ref(), Some(&pinned));
        assert_eq!(
            event.follow_ai_target.as_ref(),
            Some(&SurfaceConnection::for_artifact(PROJECT, SESSION, &pinned))
        );
    }
    assert_eq!(
        replay_research_events(&reopened, PROJECT, SESSION, 0).unwrap(),
        expected
    );
    assert_eq!(
        replay_research_events(&reopened, PROJECT, SESSION, legacy.seq).unwrap(),
        expected[1..]
    );
    assert_eq!(
        replay_research_events(&reopened, PROJECT, SESSION, first.seq).unwrap(),
        expected[1..]
    );
    assert!(
        replay_research_events(&reopened, PROJECT, SESSION, second.seq)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn rejects_uncommitted_forged_and_out_of_scope_publications_before_journaling() {
    let (_dir, store) = storage();
    store
        .create_project("other-project", "Other project")
        .unwrap();
    let foreign = store
        .publish(
            "other-project",
            "trace.csv",
            "text/csv",
            None,
            b"time,voltage\n1,2\n",
        )
        .unwrap();
    let committed = edition(&publish_trace(&store, b"time,voltage\n3,4\n"));
    let fail_observer = |_: &Event| panic!("rejected research event reached live observer");
    let emitter =
        ResearchEventEmitter::new(&store, PROJECT, SESSION, WORKER, RUN, Some(&fail_observer))
            .unwrap();
    let before = store.journal().last_seq(SESSION).unwrap();
    for invalid in [
        artifact(),
        ArtifactEditionRef {
            version: 2,
            ..committed.clone()
        },
        ArtifactEditionRef {
            sha256: "b".repeat(64),
            ..committed.clone()
        },
        ArtifactEditionRef {
            media_type: "text/plain".into(),
            surface: infer_surface_for_media_type("trace.csv", "text/plain"),
            ..committed.clone()
        },
        edition(&foreign),
    ] {
        assert!(emitter
            .emit_artifact_published(&invalid, json!({}))
            .is_err());
        assert!(emitter
            .emit_evidence_opened(Some(&invalid), None, json!({}))
            .is_err());
    }
    assert!(emitter
        .emit_planned(json!({"details": [{"syntheticProgress": 42}]}))
        .is_err());
    let foreign_target = SurfaceConnection::for_artifact("other-project", SESSION, &committed);
    assert!(emitter
        .emit_evidence_opened(Some(&committed), Some(foreign_target), json!({}))
        .is_err());
    assert_eq!(store.journal().last_seq(SESSION).unwrap(), before);
    assert!(
        ResearchEventEmitter::new(&store, "other-project", SESSION, WORKER, RUN, None).is_err()
    );
    assert!(replay_research_events(&store, "other-project", SESSION, 0).is_err());
    let inactive =
        ResearchEventEmitter::new(&store, PROJECT, SESSION, WORKER, "unstarted", None).unwrap();
    assert_eq!(
        inactive.emit_planned(json!({})).unwrap_err().code,
        "inactive_run"
    );
    assert_eq!(store.journal().last_seq(SESSION).unwrap(), before);
}

#[test]
fn replay_rejects_malformed_research_events_and_mismatched_envelopes() {
    let (_dir, store) = storage();
    let mut wrong_run = event(ResearchEventKind::ResearchPlanned);
    wrong_run.execution_id = "wrong-run".into();
    let mut wrong_project = event(ResearchEventKind::ResearchPlanned);
    wrong_project.project_id = "wrong-project".into();
    let mut wrong_session = event(ResearchEventKind::ResearchPlanned);
    wrong_session.session_id = "wrong-session".into();
    for invalid in [
        json!({"unexpected": true}),
        serde_json::to_value(wrong_run).unwrap(),
        serde_json::to_value(wrong_project).unwrap(),
        serde_json::to_value(wrong_session).unwrap(),
    ] {
        let cursor = store.journal().last_seq(SESSION).unwrap();
        store
            .journal()
            .record_event(SESSION, RUN, JOURNAL_KIND, &invalid)
            .unwrap();
        assert!(replay_research_events(&store, PROJECT, SESSION, cursor).is_err());
    }
}
