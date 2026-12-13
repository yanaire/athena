use super::{Verdict::*, *};
use serde_json::json;

// Minimal fields from q58: an existing completed run, no provider links.
fn completed() -> Value {
    json!({
        "thread":{"id":"demo","providerInstanceId":"codex",
            "modelSelection":{"instanceId":"codex","model":"gpt-6-astra"},
            "activeProviderThreadId":null},
        "runs":[{"id":"run","threadId":"demo","providerInstanceId":"codex",
            "providerThreadId":null,"status":"completed"}],
        "providerSessions":[],"providerThreads":[]
    })
}

fn row(id: &str, session: Option<&str>) -> Value {
    json!({"id":id,"driver":"codex","appThreadId":"demo",
        "providerInstanceId":"codex","providerSessionId":session,"nativeThreadRef":null})
}

fn session(id: &str, status: &str, support: bool) -> Value {
    json!({"id":id,"status":status,"providerInstanceId":"codex","driver":"codex",
        "capabilities":{"sessions":{"supportsProviderSwitchingViaHandoff":support}}})
}

fn linked() -> Value {
    let mut p = completed();
    p["thread"]["activeProviderThreadId"] = json!("pt");
    p["providerThreads"] = json!([row("pt", Some("bound"))]);
    p["providerSessions"] = json!([session("bound", "stopped", true)]);
    p
}

fn read(p: &Value) -> Verdict {
    assess(p, "demo", "codex")
}

#[test]
fn q58_is_not_a_general_lock_on_existing_threads() {
    let p = completed();
    assert_eq!(read(&p), Denied);
    assert_eq!(started_change(&p, "demo", "codex", "codex"), Allowed);
    for next in ["codex-alt", "claudeAgent"] {
        assert_eq!(started_change(&p, "demo", "codex", next), Denied);
        assert_eq!(started_change(&linked(), "demo", "codex", next), Allowed);
    }
    assert_eq!(
        started_change(&p, "demo", "codex-alt", "codex-alt"),
        Unverified
    );
}

#[test]
fn explicit_links_win_even_for_stopped_or_failed_sessions() {
    let mut p = linked();
    for status in [
        "starting", "ready", "running", "waiting", "stopped", "error",
    ] {
        for (supported, expected) in [(true, Allowed), (false, Denied)] {
            p["providerSessions"] = json!([
                session("bound", status, supported),
                session("last", "running", !supported)
            ]);
            assert_eq!(read(&p), expected, "{status}");
        }
    }
}

#[test]
fn detached_source_requires_correct_saved_thread_not_native_reference() {
    let mut p = linked();
    p["providerSessions"] = json!([session("unrelated", "ready", false)]);
    assert_eq!(read(&p), Allowed);
    p["providerThreads"][0]["nativeThreadRef"] = json!({"nativeId":"mock"});
    assert_eq!(read(&p), Allowed);
    for status in ["preparing", "starting", "running", "waiting"] {
        p["runs"][0]["status"] = json!(status);
        assert_eq!(read(&p), AwaitingSession);
    }
    p["runs"][0]["status"] = json!("completed");
    p["thread"]["activeProviderThreadId"] = Value::Null;
    assert_eq!(read(&p), Denied);
}

#[test]
fn first_local_attached_is_not_the_last_live_session() {
    let mut p = completed();
    p["providerSessions"] = json!([
        session("first", "ready", false),
        session("last", "ready", true),
        session("stale", "error", false)
    ]);
    assert_eq!(read(&p), Allowed);
    p["providerThreads"] = json!([row("pt", Some("first")), row("pt2", Some("last"))]);
    assert_eq!(read(&p), Denied);
    p["runs"][0]["status"] = json!("running");
    p["runs"][0]["providerThreadId"] = json!("pt2");
    p["thread"]["activeProviderThreadId"] = json!("pt");
    assert_eq!(read(&p), Allowed);
}

#[test]
fn active_run_precedes_import_and_queue_is_not_active() {
    let mut p = completed();
    p["thread"]["historyOrigin"] = json!("v1_import");
    assert_eq!(read(&p), Allowed);
    p["runs"][0]["status"] = json!("preparing");
    assert_eq!(read(&p), AwaitingSession);
    p["runs"][0]["status"] = json!("queued");
    assert_eq!(read(&p), Allowed);
    p["thread"]["historyOrigin"] = json!("native");
    assert_eq!(read(&p), Denied);
    p["runs"] = json!([]);
    assert_eq!(read(&p), Allowed);
}

#[test]
fn wrong_visit_previous_account_or_foreign_attachment_never_decide() {
    assert_eq!(assess(&linked(), "other", "codex"), Unverified);
    assert_eq!(assess(&linked(), "demo", "codex-alt"), Unverified);
    for path in [
        "/thread/modelSelection/instanceId",
        "/runs/0/threadId",
        "/providerThreads/0/appThreadId",
        "/providerThreads/0/providerInstanceId",
        "/providerSessions/0/providerInstanceId",
        "/providerSessions/0/driver",
    ] {
        let mut p = linked();
        *p.pointer_mut(path).unwrap() = json!("other");
        assert_eq!(read(&p), Unverified, "{path}");
    }
    let mut p = linked();
    p["runs"][0]["providerInstanceId"] = json!("older");
    assert_eq!(read(&p), Allowed); // historical providers can legitimately differ
    p["runs"][0]["status"] = json!("waiting");
    assert_eq!(read(&p), Unverified);
}

#[test]
fn duplicate_ids_and_unavailable_fields_are_not_empty_history() {
    for key in ["runs", "providerSessions", "providerThreads"] {
        let mut p = linked();
        let duplicate = p[key][0].clone();
        p[key].as_array_mut().unwrap().push(duplicate);
        assert_eq!(read(&p), Unverified);
        p.as_object_mut().unwrap().remove(key);
        assert_eq!(read(&p), Unverified);
    }
    let mut p = linked();
    p["providerSessions"][0]["capabilities"] = json!({});
    assert_eq!(read(&p), Unverified);
    assert_eq!(read(&Value::Null), Unverified);
}
