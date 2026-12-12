use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
mod links;
mod read;
mod write;

pub(super) const NAMES: &[&str] = &[
    "link_pull_request",
    "link_pull_requests",
    "unlink_pull_request",
    "unlink_pull_requests",
    "list_thread_pull_requests",
    "watch_pull_request",
    "unwatch_pull_request",
    "read_pull_request_guide",
    "write_pull_request_guides",
    "pull_request_read",
    "pull_request_list",
    "pull_request_create",
    "pull_request_update",
    "pull_request_respond",
    "pull_request_review",
    "pull_request_merge",
    "ci_logs",
    "ci_rerun",
];
fn compact(t: &Value) -> Value {
    pick(t, &["host", "repository", "number", "url"])
}
fn token(scope: &Value, position: Value) -> Value {
    if position.is_null() {
        return Value::Null;
    }
    json!(B64.encode(json!({"scope":digest(scope.to_string()),"page":position}).to_string()))
}
fn decode(input: &Value, scope: &Value) -> Result<Value> {
    let Some(cursor) = input["cursor"].as_str() else {
        return Ok(Value::Null);
    };
    ensure!(cursor.len() <= 32768, "Invalid cursor");
    let data: Value = serde_json::from_slice(&B64.decode(cursor)?)?;
    ensure!(
        data["scope"] == digest(scope.to_string()),
        "Cursor belongs to another request"
    );
    Ok(data["page"].clone())
}
impl Call<'_> {
    fn pr(&self, name: &str, reference: &Value, args: Value) -> Result<Value> {
        self.host.forge_api(
            &format!("pullRequests.{name}"),
            &merged(reference.clone(), args),
        )
    }
    fn reference(&self, input: &Value) -> Result<Value> {
        self.host
            .pull_target(self.project_id()?, &self.turn.cwd, input)
    }
    pub(super) fn pulls(&self) -> Result<Value> {
        match self.name {
            "pull_request_list" => return self.pr_list(),
            "write_pull_request_guides" => {
                self.may_write()?;
                let entries = rows(self.input, "pullRequests")
                    .iter()
                    .map(|v| {
                        let result = self.reference(v).and_then(|target| {
                            let info = self.pr("generateReviewGuide", &target, Value::Null)?;
                            Ok(merged(compact(&target), info))
                        });
                        result
                            .unwrap_or_else(|e| merged(compact(v), json!({"error":e.to_string()})))
                    })
                    .collect::<Vec<_>>();
                return Ok(json!({"guides":entries}));
            }
            "pull_request_read"
            | "pull_request_respond"
            | "pull_request_merge"
            | "pull_request_review"
            | "pull_request_update"
            | "read_pull_request_guide"
            | "ci_logs"
            | "ci_rerun" => {}
            _ => return self.pr_links(),
        }
        let target = self.reference(self.input)?;
        match self.name {
            "read_pull_request_guide" => {
                let mut guide = self.pr("reviewGuide", &target, Value::Null)?;
                guide["stale"] = json!(
                    guide["guide"].is_object()
                        && guide["currentHeadSha"].is_string()
                        && guide["guide"]["headSha"] != guide["currentHeadSha"]
                );
                Ok(merged(compact(&target), guide))
            }
            "pull_request_read" => self.pr_read(&target),
            "ci_logs" | "ci_rerun" => {
                let retry = self.name == "ci_rerun";
                if retry {
                    self.may_write()?;
                }
                let args = merged(target.clone(), pick(self.input, &["check", "tailLines"]));
                Ok(merged(
                    compact(&target),
                    self.host.pull_checks(&args, retry)?,
                ))
            }
            _ => self.pr_write(target),
        }
    }
}

pub(super) async fn create(turn: &Turn, args: Value) -> Result<Value> {
    let worker = turn.clone();
    let input = args.clone();
    let (preview, full) = tokio::task::spawn_blocking(move || {
        let call = Call::new(&worker, "pull_request_create", &input)?;
        call.may_write()?;
        let action = call
            .host
            .prepare_pull(call.project_id()?, &worker.cwd, &input)?;
        Ok::<_, anyhow::Error>((action, call.full().is_ok()))
    })
    .await??;
    if !full {
        let body = format!(
            "Git push and open a pull request (including the repository’s push hooks)\n{}\n{} → {}   {}\n{}\n{}\n{}",
            s(&preview, "remote"),
            s(&preview, "head"),
            s(&preview, "base"),
            s(&preview, "sha"),
            s(&preview, "account"),
            s(&args, "title"),
            s(&args, "body")
        );
        let reply = turn
            .approval(
                "command",
                body,
                &[("accept", "Push once"), ("decline", "Decline")],
            )
            .await?;
        ensure!(reply == "accept", "User declined the push");
    }
    let worker = turn.clone();
    tokio::task::spawn_blocking(move || {
        let call = Call::new(&worker, "pull_request_create", &args)?;
        if full {
            call.full()?;
        } else {
            call.may_write()?;
        }
        let mut target = call
            .host
            .create_pull(call.project_id()?, &worker.cwd, &args, &preview)?;
        let source = if flag(&target, "created") {
            "created"
        } else {
            "agent"
        };
        if let Err(e) = call.set_link(&worker.thread, &target, "link", json!({"source":source})) {
            target["linkError"] = json!(format!(
                "The PR exists, but could not be linked. Do not create again: {e}"
            ));
        }
        Ok(target)
    })
    .await?
}
