//! The fork has no shared analytics account. Reports stay in this profile
//! unless its operator explicitly supplies a destination. The transport can
//! send the reviewed preview, never a whole projection or a provider session.
use crate::{
    Host,
    db::{Projection, records},
    flag, id, now, required,
    worker::Turn,
};
use anyhow::{Context, Result, bail, ensure};
use regex::Regex;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::sync::LazyLock;

const GROUP: &str = "agent-feedback";
static PRIVATE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?i)(?:(?:https?|ssh|file|op)://[^\s]+|[\w+.-]+@[\w.-]+\.[a-z]{2,}|(?:^|\s)(?:[a-z]:\\|~[\\/]|/[^\s/]+/|\\\\)[^\n]*|(?:bearer|password|secret|token|api[_-]?key)\s*[:= ]\s*\S+|(?:sk-|gh[pousr]_|github_pat_|glpat-|npm_|xox[abprs]-|AKIA|ASIA)[\w-]+|[a-z0-9_+=-]{30,})"
).unwrap()
});
fn scrub(s: &str, hide: &[String], cap: usize) -> String {
    let mut text = s.chars().take(cap.saturating_add(256)).collect::<String>();
    for value in hide.iter().filter(|v| v.len() >= 3) {
        text = text.replace(value, "[redacted]");
    }
    PRIVATE
        .replace_all(&text, "[redacted]")
        .chars()
        .take(cap)
        .collect()
}
fn trace(p: &Projection, turns: usize, hide: &[String], conversation: bool) -> Value {
    let runs = p.rows("runs");
    let start = runs.len().saturating_sub(turns.clamp(1, 5));
    let mut entries = Vec::new();
    let mut remaining = 12000;
    let mut truncated = turns > 5;
    let mut with_text = 0;
    for (index, run) in runs[start..].iter().enumerate() {
        let mut saw_text = false;
        for v in p
            .rows("turnItems")
            .iter()
            .filter(|i| i["runId"] == run["id"])
        {
            if entries.len() >= 150 {
                truncated = true;
                break;
            }
            let mut record = json!({"turn":index+1});
            match v["type"].as_str() {
                Some("user_message" | "assistant_message") => {
                    let text = v["text"].as_str().unwrap_or("");
                    record["type"] = json!(if v["type"] == "user_message" {
                        "user"
                    } else {
                        "assistant"
                    });
                    let len = text.chars().count();
                    record["length"] = json!(len);
                    if conversation {
                        let cap = remaining.min(2000);
                        if cap > 0 {
                            record["text"] = json!(scrub(text, hide, cap));
                            remaining -= cap.min(len);
                            saw_text = true;
                        }
                        truncated |= len > cap;
                    }
                }
                Some("command_execution" | "dynamic_tool" | "subagent" | "file_change") => {
                    record["type"] = json!("tool");
                    record["tool"] = v["type"].clone();
                    record["outcome"] = json!(match v["status"].as_str() {
                        Some("completed") => "ok",
                        Some("failed") => "error",
                        _ => "unfinished",
                    });
                }
                _ => continue,
            }
            entries.push(record);
        }
        with_text += usize::from(saw_text);
    }
    json!({"turns":runs.len()-start,"textTurns":with_text,"truncated":truncated,"entries":entries})
}
fn mode(db: &Connection) -> Result<String> {
    let settings = crate::config::providers::stored(db)?;
    Ok(settings["agentFeedback"]["mode"]
        .as_str()
        .unwrap_or("off")
        .to_string())
}
pub(crate) fn endpoint() -> Option<url::Url> {
    let url = std::env::var("T3CODE_FEEDBACK_ENDPOINT").ok()?;
    crate::mcp::settings::address(&url).ok()
}
fn preview(host: &Host, input: &Value, p: Option<&Projection>) -> Result<Value> {
    let mut hide = vec![
        host.state.to_string_lossy().into_owned(),
        host.roots.project.to_string_lossy().into_owned(),
    ];
    if let Some(home) = std::env::home_dir() {
        hide.push(home.to_string_lossy().into_owned());
    }
    if let Some(p) = p {
        for k in ["id", "projectId", "branch", "worktreePath"] {
            if let Some(s) = p.0["thread"][k].as_str() {
                hide.push(s.into());
            }
        }
    }
    let kind = required(input, "kind")?;
    ensure!(
        matches!(
            kind,
            "bug" | "confusing" | "missing_capability" | "wrong_docs" | "other"
        ),
        "Unknown feedback category"
    );
    let subject = required(input, "subject")?;
    let subject = if crate::mcp::known_tool(subject)
        || matches!(
            subject,
            "t3" | "t3 app"
                | "t3 thread"
                | "t3 workflow"
                | "t3 status"
                | "t3 feedback"
                | "t3 doctor"
        ) {
        subject
    } else {
        "general"
    };
    let mut doc = json!({"kind":kind,"subject":subject,"trace":null});
    for key in ["expected", "actual", "workaround"] {
        doc[key] = json!(scrub(input[key].as_str().unwrap_or_default(), &hide, 300));
    }
    if let Some(p) = p.filter(|_| flag(input, "userRequested")) {
        let turns = input["turns"].as_u64().unwrap_or(1) as usize;
        doc["trace"] = trace(p, turns, &hide, false);
        doc["conversation"] = trace(p, turns, &hide, true);
    }
    Ok(doc)
}

fn record(
    db: &Connection,
    key: &str,
    mut doc: Value,
    source: &str,
    thread: Option<&str>,
    run: Option<&str>,
    requested: bool,
) -> Result<Value> {
    let mut fields = json!({"source":source,"threadId":thread,"id":key,"createdAt":now(),"sent":false,"userRequested":requested,"runId":run});
    doc.as_object_mut()
        .context("Invalid report")?
        .append(fields.as_object_mut().unwrap());
    records::put(db, GROUP, key, &doc)?;
    Ok(doc)
}
impl Host {
    fn deliver_feedback(&self, report: &mut Value) -> bool {
        let Some(url) = endpoint() else { return false };
        let requested = flag(report, "userRequested");
        let mut payload = json!({"event":"agent.feedback","kind":report["kind"],"subject":report["subject"],"source":report["source"],
            "trace":report["trace"],"userRequested":requested});
        if requested {
            for k in ["expected", "actual", "workaround"] {
                payload[k] = report[k].clone();
            }
        }
        let Ok(client) = reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(12))
            .redirect(reqwest::redirect::Policy::none())
            .build()
        else {
            return false;
        };
        if !client
            .post(url)
            .json(&payload)
            .send()
            .is_ok_and(|r| r.status().is_success())
        {
            return false;
        }
        report["sent"] = json!(true);
        if let Some(id) = report["id"].as_str() {
            let _ = self.database.put(GROUP, id, report);
        }
        true
    }
    pub(crate) fn submit_feedback(&self, turn: Option<&Turn>, input: &Value) -> Result<Value> {
        let key = id();
        let requested = flag(input, "userRequested");
        let mut report=self.database.transaction(|db,_|{
            let enabled=mode(db)?;
            ensure!(matches!(enabled.as_str(),"auto"|"on-request"),"Agent feedback is turned off");
            ensure!(enabled=="auto"||requested,"Only feedback the user asked for is enabled");
            let mut p=turn.map(|t|Projection::load(db,&t.thread)).transpose()?;
            let mut preview=preview(self,input,p.as_ref())?;
            if let (Some(turn),Some(p))=(turn,p.as_mut()){
                ensure!(p.row("runs",&turn.run)?["completedAt"].is_null(),"Run has stopped");
                if requested{
                    ensure!(p.rows("turnItems").iter().filter(|v|v["type"]=="feedback_request"&&v["runId"]==turn.run).count()<3,"Feedback card limit reached");
                    let conversation=preview.as_object_mut().unwrap().remove("conversation").unwrap();
                    let mut card=json!({"type":"feedback_request","feedbackStatus":"pending","preview":preview});
                    if conversation["textTurns"]!=0{card["conversationTrace"]=conversation;}
                    p.item(&turn.run,&format!("turn-item:feedback-request:{key}"),"completed",card)?;
                    p.save(db)?;
                    return Ok(json!({"status":"awaiting_approval","note":"Shown to the user. They decide whether to include conversation text. Do not wait or submit again."}));
                }
                ensure!(records::list(db,GROUP)?.iter().filter(|v|v["runId"]==turn.run&&!flag(v,"userRequested")).count()<3,"Report limit reached");
                record(db,&key,preview,"mcp",Some(&turn.thread),Some(&turn.run),false)
            }else{
                ensure!(!requested,"Reports requesting a user decision need a live conversation");
                let since=(chrono::Utc::now()-chrono::Duration::hours(1)).to_rfc3339();
                ensure!(records::list(db,GROUP)?.iter().filter(|v|v["source"]=="cli"&&v["createdAt"].as_str().is_some_and(|t|t>=since.as_str())).count()<10,"Feedback rate limit reached");
                record(db,&key,preview,"cli",None,None,false)
            }
        })?;
        if report["status"] != "awaiting_approval" {
            self.deliver_feedback(&mut report);
        }
        Ok(report)
    }

    pub(crate) fn answer_feedback(&self, input: &Value) -> Result<Value> {
        let thread = required(input, "threadId")?;
        let item = required(input, "turnItemId")?;
        let key = item
            .strip_prefix("turn-item:feedback-request:")
            .context("Unknown report")?;
        let answer = required(input, "answer")?;
        let result = self.database.transaction(|db, _| {
            let mut p = Projection::load(db, thread)?;
            let entry = p.row("turnItems", item)?;
            ensure!(
                entry["type"] == "feedback_request" && entry["feedbackStatus"] == "pending",
                "This feedback request already closed"
            );
            let run = required(entry, "runId")?.to_owned();
            let mut status = "declined";
            let report = match answer {
                "send" if mode(db)? == "off" => {
                    status = "cancelled";
                    None
                }
                "send" => {
                    let mut doc = entry["preview"].clone();
                    if flag(input, "includeConversation") && entry["conversationTrace"].is_object()
                    {
                        doc["trace"] = entry["conversationTrace"].clone();
                    }
                    ensure!(
                        records::read(db, GROUP, key)?.is_none(),
                        "Report already recorded"
                    );
                    status = "cancelled";
                    Some(record(db, key, doc, "mcp", Some(thread), Some(&run), true)?)
                }
                "decline" => None,
                _ => bail!("Unknown feedback answer"),
            };
            p.item(&run, item, "completed", json!({"feedbackStatus":status}))?;
            p.save(db)?;
            Ok(report)
        })?;
        if let Some(mut report) = result
            && self.deliver_feedback(&mut report)
        {
            self.database.transaction(|db, _| {
                let mut p = Projection::load(db, thread)?;
                let run = required(p.row("turnItems", item)?, "runId")?.to_owned();
                p.item(&run, item, "completed", json!({"feedbackStatus":"sent"}))?;
                p.save(db)
            })?;
        }
        Ok(Value::Null)
    }
    pub(crate) fn feedback_local(&self, method: &str, input: &Value) -> Result<Value> {
        match method {
            "desktop.feedback.submit" => self.submit_feedback(None, input),
            "desktop.feedback.list" => {
                let max = input["limit"].as_u64().unwrap_or(50).clamp(1, 250) as usize;
                let mut records = self.database.list(GROUP)?;
                records.retain(|v| {
                    !input["threadId"].is_string() || v["threadId"] == input["threadId"]
                });
                records.truncate(max);
                Ok(
                    json!({"reports":records,"destination":endpoint().map(|e|e.origin().ascii_serialization())}),
                )
            }
            _ => bail!("Unknown feedback method"),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scrub_identity_and_paths() {
        let text = "Hello fixture.tld name@domain.example Bearer some_value\nopen /Users/some name/private";
        let cleaned = scrub(text, &["fixture.tld".to_owned()], 300);
        for s in ["fixture", "@", "some_value", "Users", "private"] {
            assert!(!cleaned.contains(s));
        }
    }
}
