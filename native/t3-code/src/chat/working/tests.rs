use super::*;
use crate::locale::{self, Language};
use serde_json::json;

const START: &str = "2026-01-02T09:00:00.250+09:00";
const BASE: i64 = 1767312000250;

fn sample() -> (Value, Value) {
    let thread = json!({"id":"t","projectId":"p","updatedAt":START,"providerInstanceId":"a","modelSelection":{"instanceId":"a"}});
    let mut row = thread.clone();
    row.as_object_mut().unwrap().extend(json!({
        "activeRunId":"r","latestRunId":"r","latestRunStartedAt":START,"activityRunStartedAt":START,
        "status":"running","activityRunStatus":"running","latestRunCompletedAt":null,"pendingRuntimeRequest":null
    }).as_object().unwrap().clone());
    let shell = json!({"projects":[{"id":"p","workspaceRoot":"demo"}],"threads":[row]});
    let detail = json!({
      "thread":thread,"runtimeRequests":[],
      "runs":[{"threadId":"t","id":"r","providerInstanceId":"a","modelSelection":{"instanceId":"a"},
        "userMessageId":"m","status":"running","queueHeld":false,"requestedAt":"2026-01-01T23:00:00Z","startedAt":START,"completedAt":null,"rootNodeId":"n"}],
      "nodes":[{"threadId":"t","runId":"r","id":"n","rootNodeId":"n","kind":"root_turn","status":"running","startedAt":START,"completedAt":null,"runtimeRequestId":null}],
      "messages":[{"threadId":"t","runId":"r","nodeId":"n","id":"m","createdBy":"user","creationSource":"web","text":"question","role":"user","attachments":[],"streaming":false}],
      "turnItems":[{"threadId":"t","runId":"r","nodeId":"n","id":"item","updatedAt":START,"type":"user_message","createdBy":"user","creationSource":"web","text":"question","inputIntent":"turn_start","status":"completed","attachments":[],"messageId":"m"}]
    });
    (shell, detail)
}

fn result(shell: &Value, detail: &Value, now: i64) -> Option<Working> {
    let target = ThreadTarget {
        env: "env",
        project: "p",
        thread: "t",
        generation: 1,
        shell,
        detail,
        row: &shell["threads"][0],
    };
    target.resolve()?;
    resolve(&target, "a", now)
}

#[test]
fn timeline_seconds_use_the_actual_start_not_the_time_queued() {
    let (shell, detail) = sample();
    for (seconds, en, ko) in [
        (0, "0s", "0초"),
        (1, "1s", "1초"),
        (59, "59s", "59초"),
        (60, "1m 0s", "1분 0초"),
        (65, "1m 5s", "1분 5초"),
        (3599, "59m 59s", "59분 59초"),
        (3600, "1h", "1시간"),
        (3605, "1h 5s", "1시간 5초"),
        (3660, "1h 1m 0s", "1시간 1분 0초"),
        (3661, "1h 1m 1s", "1시간 1분 1초"),
    ] {
        let timer = result(&shell, &detail, BASE + seconds * 1_000 + 999).unwrap();
        assert_eq!(timer.after, 0);
        locale::activate(Language::English);
        assert_eq!(label(timer.seconds), format!("Working for {en}"));
        locale::activate(Language::Korean);
        assert_eq!(label(timer.seconds), format!("작업 중 {ko}"));
    }
    locale::activate(Language::English);
    assert!(result(&shell, &detail, BASE - 1).is_none());
    for time in [
        json!(null),
        json!(""),
        json!("2026-02-30T12:00:00Z"),
        json!("2025-01-01T12:00:00Z"),
        json!(0),
    ] {
        let (mut s, mut d) = sample();
        s["threads"][0]["latestRunStartedAt"] = time.clone();
        s["threads"][0]["activityRunStartedAt"] = time.clone();
        d["runs"][0]["startedAt"] = time.clone();
        d["nodes"][0]["startedAt"] = time;
        assert!(result(&s, &d, BASE).is_none());
    }
}

#[test]
fn tools_do_not_restart_the_clock_and_the_first_reply_ends_it() {
    let (shell, mut d) = sample();
    let items = d["turnItems"].as_array_mut().unwrap();
    items.insert(
        0,
        json!({"type":"assistant_message","id":"older","runId":"other","threadId":"t"}),
    );
    items.push(json!({"id":"tool","threadId":"t","runId":"r","type":"command_execution","status":"running"}));
    assert_eq!(result(&shell, &d, BASE + 2300).unwrap().after, 1);
    d["turnItems"][2]["status"] = json!("completed");
    assert_eq!(result(&shell, &d, BASE + 4200).unwrap().seconds, 4);
    for kind in [
        "assistant_message",
        "run_interrupt_request",
        "approval_request",
        "secret_request",
        "notification",
        "error",
        "proposed_plan",
        "user_message",
    ] {
        let mut changed = d.clone();
        changed["turnItems"].as_array_mut().unwrap().push(json!({"id":"later","threadId":"t","runId":"r","type":kind,"status":"running","streaming":true,"text":""}));
        assert!(result(&shell, &changed, BASE).is_none(), "{kind}");
    }
    d["messages"]
        .as_array_mut()
        .unwrap()
        .push(json!({"runId":"r","id":"reply","role":"assistant"}));
    assert!(result(&shell, &d, BASE).is_none());
}

#[test]
fn no_waiting_or_completed_turn_ambiguous_owner_or_duplicate() {
    for (path, value) in [
        ("/thread/projectId", json!("other")),
        ("/thread/environmentId", json!("other")),
        ("/thread/guestShare", json!({})),
        ("/thread/archivedAt", json!(START)),
        ("/runs/0/providerInstanceId", json!("b")),
        ("/nodes/0/status", json!("waiting")),
        ("/nodes/0/rootNodeId", json!("subagent")),
        ("/nodes/0/runtimeRequestId", json!("await")),
        ("/runs/0/status", json!("paused")),
        ("/runs/0/status", json!("queued")),
        ("/runs/0/completedAt", json!(START)),
        ("/runs/0/queueHeld", json!(true)),
        ("/turnItems/0/inputIntent", json!("steer")),
        ("/turnItems/0/attachments", json!([{}])),
        ("/turnItems/0/secretStatus", json!("pending")),
        ("/turnItems/0/threadId", json!("b")),
        ("/turnItems/0/createdBy", json!("agent")),
        ("/messages/0/role", json!("assistant")),
        ("/runtimeRequests", json!([{"status":"pending"}])),
    ] {
        let (s, mut d) = sample();
        let (parent, key) = path.rsplit_once('/').unwrap();
        d.pointer_mut(parent).unwrap()[key] = value;
        assert!(result(&s, &d, BASE).is_none(), "{path}");
    }
    for (key, value) in [
        ("pendingRuntimeRequest", json!({"id":"ask"})),
        ("activeRunId", json!("b")),
        ("activityRunStatus", json!("waiting")),
        ("latestRunStartedAt", json!(null)),
        ("blockedOnThreadWait", json!(true)),
        ("updatedAt", json!("other")),
    ] {
        let (mut s, d) = sample();
        s["threads"][0][key] = value;
        assert!(result(&s, &d, BASE).is_none(), "{key}");
    }
    for key in ["messages", "turnItems", "nodes", "runs"] {
        let (s, mut d) = sample();
        let same = d[key][0].clone();
        d[key].as_array_mut().unwrap().push(same);
        assert!(result(&s, &d, BASE).is_none(), "{key}");
    }
}

#[test]
fn display_is_paint_only_keeps_ids_and_fits_or_skips_narrow_widths() {
    use egui::{Context, Frame, RawInput, Rect, Shape, pos2, vec2};
    for (width, lang, expected) in [
        (500., Language::English, Some("Working for 1m 5s")),
        (260., Language::Korean, Some("작업 중 1분 5초")),
        (90., Language::English, Some("Working...")),
        (12., Language::English, None),
    ] {
        locale::activate(lang);
        let output = Context::default().run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(width, 176.))),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(Frame::NONE)
                    .show(ctx, |ui| {
                        let id = ui.next_auto_id();
                        let start = ui.cursor().top();
                        let timer = Working {
                            after: 1,
                            seconds: 65,
                        };
                        show(ui, Some(&timer), 0);
                        show(ui, None, 1);
                        assert_eq!(start, ui.cursor().top());
                        show(ui, Some(&timer), 1);
                        assert_eq!(id, ui.next_auto_id());
                        assert_eq!(
                            ui.cursor().top() - start,
                            if expected.is_some() { 37. } else { 0. }
                        );
                    });
            },
        );
        let labels: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                Shape::Text(t) => {
                    assert!(t.pos.x >= 4. && t.pos.x + t.galley.size().x <= width - 4.);
                    Some(t.galley.text())
                }
                _ => None,
            })
            .collect();
        assert_eq!(labels, expected.into_iter().collect::<Vec<_>>());
        assert!(output.platform_output.commands.is_empty());
    }
    locale::activate(Language::English);
}
