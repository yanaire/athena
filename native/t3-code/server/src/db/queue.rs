//! The outbox and its display order change in the same transaction. A live
//! steer is reserved until acknowledged. Loss of the peer leaves it held and
//! visible for review, never automatically submitted as a new provider turn.
use super::turns::find_mut;
use super::*;

struct Entry {
    run: String,
    state: i32,
    intent: Value,
}

impl Projection {
    fn queued(&self, db: &Connection) -> Result<Vec<Entry>> {
        let thread = required(&self.0["thread"], "id")?;
        let mut stmt = db.prepare_cached(
            "SELECT run,started,body FROM outbox WHERE thread=? AND started<>1 ORDER BY rowid",
        )?;
        let records = stmt.query_map([thread], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i32>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        records
            .map(|row| {
                let (run, state, raw) = row?;
                Ok(Entry {
                    run,
                    state,
                    intent: serde_json::from_str(&raw)?,
                })
            })
            .collect()
    }

    // A ready outbox row is not evidence of provider acceptance. On startup
    // only restore direct, unclaimed chat prompts here. Workspace preparation,
    // steering and automated work each have their own delivery rules.
    pub(crate) fn unclaimed_prompts(&self, db: &Connection) -> Result<Vec<String>> {
        let mut prompts = Vec::new();
        for entry in self.queued(db)? {
            if entry.state != 0
                || entry.intent.get("steerTo").is_some()
                || (!entry.intent["strategy"].is_null()
                    && entry.intent["strategy"]["type"] != "root")
            {
                continue;
            }
            let run = self.row("runs", &entry.run)?;
            // Rust calls an initial, not-yet-claimed turn "preparing" even
            // for a plain message (the original calls this "starting").
            if !matches!(
                run["status"].as_str(),
                Some("preparing" | "starting" | "queued")
            ) || !run["startedAt"].is_null()
                || !run["completedAt"].is_null()
            {
                continue;
            }
            let message = self.row("messages", required(run, "userMessageId")?)?;
            if message["role"] == "user"
                && message["createdBy"] == "user"
                && matches!(
                    message["creationSource"].as_str(),
                    Some("web" | "desktop" | "mobile" | "cli")
                )
                && message["context"]["guest"].is_null()
                && message["scheduledTaskId"].is_null()
                && message["notification"].is_null()
                && message["delegatedCompletion"].is_null()
            {
                prompts.push(entry.run);
            }
        }
        Ok(prompts)
    }

    pub(crate) fn restore_prompts(&mut self, db: &Connection, prompts: &[String]) -> Result<()> {
        let at = now();
        let mut messages = std::collections::HashMap::with_capacity(prompts.len());
        for run in prompts {
            ensure!(
                db.execute(
                    "UPDATE outbox SET started=-1 WHERE thread=? AND run=? AND started=0",
                    (required(&self.0["thread"], "id")?, run)
                )? == 1,
                "Outbox changed during recovery"
            );
            let row = find_mut(&mut self.0, "runs", run)?;
            row["status"] = json!("queued");
            messages.insert(run.as_str(), required(row, "userMessageId")?.to_owned());
        }
        for item in self.rows_mut("turnItems") {
            if item["type"] == "user_message"
                && item["runId"]
                    .as_str()
                    .and_then(|r| messages.get(r))
                    .is_some_and(|id| item["messageId"] == id.as_str())
            {
                item["inputIntent"] = json!("queued_turn");
                item["status"] = json!("pending");
                item["startedAt"] = Value::Null;
                item["completedAt"] = Value::Null;
                item["updatedAt"] = json!(at);
            }
        }
        self.sync_queue(db)?;
        self.save_preserving_activity(db)
    }

    pub fn sync_queue(&mut self, db: &Connection) -> Result<()> {
        let queue = self.queued(db)?;
        for (i, entry) in queue.iter().enumerate() {
            let row = find_mut(&mut self.0, "runs", &entry.run)?;
            row["queueHeld"] = json!(entry.state == -1);
            row["queuePosition"] = if row["status"] == "queued" {
                json!(i + 1)
            } else {
                Value::Null
            };
        }
        Ok(())
    }

    fn reorder(&mut self, db: &Connection, queue: Vec<Entry>) -> Result<()> {
        let thread = required(&self.0["thread"], "id")?.to_owned();
        let mut sorted = queue
            .iter()
            .map(|entry| {
                self.row("runs", &entry.run)?["ordinal"]
                    .as_u64()
                    .context("Invalid run ordinal")
            })
            .collect::<Result<Vec<_>>>()?;
        sorted.sort_unstable();
        db.execute(
            "DELETE FROM outbox WHERE thread=? AND started<>1",
            [&thread],
        )?;
        for (ordinal, entry) in sorted.into_iter().zip(queue) {
            db.execute(
                "INSERT INTO outbox(run,thread,started,body) VALUES(?,?,?,?)",
                params![entry.run, thread, entry.state, entry.intent.to_string()],
            )?;
            find_mut(&mut self.0, "runs", &entry.run)?["ordinal"] = json!(ordinal);
            for item in self
                .rows_mut("turnItems")
                .iter_mut()
                .filter(|item| item["runId"] == entry.run)
            {
                item["ordinal"] =
                    json!(ordinal * 1_000_000 + item["ordinal"].as_u64().unwrap_or(1) % 1_000_000);
            }
        }
        self.rows_mut("runs").sort_by_key(|r| r["ordinal"].as_u64());
        self.rows_mut("turnItems")
            .sort_by_key(|r| r["ordinal"].as_u64());
        self.sync_queue(db)
    }

    pub fn queue_command(&mut self, db: &Connection, kind: &str, input: &Value) -> Result<()> {
        let mut queue = self.queued(db)?;
        if kind == "queue.resume" {
            for entry in &mut queue {
                if entry.intent.get("steerTo").is_none() {
                    entry.state = 0;
                }
            }
            return self.reorder(db, queue);
        }
        let run = required(input, "runId")?;
        let index = queue
            .iter()
            .position(|e| e.run == run)
            .context("Turn is no longer queued")?;
        let mut entry = queue.remove(index);
        ensure!(
            entry.intent.get("steerTo").is_none(),
            "Steering in progress"
        );
        match kind {
            "queued-run.cancel" => {
                crate::guest::cancelled(self, run)?;
                self.finish(db, run, "cancelled", None)
            }
            "queued-run.reorder" => {
                let target = if let Some(before) = input["beforeRunId"].as_str() {
                    if before == run {
                        return Ok(());
                    }
                    queue
                        .iter()
                        .position(|e| e.run == before)
                        .context("Target is no longer queued")?
                } else {
                    queue.len()
                };
                queue.insert(target, entry);
                self.reorder(db, queue)
            }
            "prepared-run.release" | "queued-run.start" => {
                if kind == "prepared-run.release" {
                    ensure!(entry.state == -1, "Turn is not held");
                }
                entry.state = 0;
                queue.insert(if kind == "queued-run.start" { 0 } else { index }, entry);
                self.reorder(db, queue)
            }
            "queued-run.edit" => {
                let row = self.row("runs", run)?.clone();
                let key = required(&row, "userMessageId")?;
                let message = self.row("messages", key)?;
                ensure!(
                    message["context"]["guest"].is_null()
                        && input["context"].get("guest").is_none(),
                    "Cannot edit guest attribution"
                );
                let context = input
                    .get("context")
                    .map(|value| super::composer::author_context(message, value))
                    .transpose()?;
                let attachments = input
                    .get("attachments")
                    .unwrap_or(&message["attachments"])
                    .clone();
                let text = input["text"].as_str().context("Missing text")?;
                let files = attachments.as_array().context("Invalid attachments")?;
                validate_message(db, text, files)?;
                if let Some(selection) = input.get("modelSelection") {
                    required(selection, "model")?;
                    let instance = required(selection, "instanceId")?;
                    let driver = crate::config::providers::driver(
                        &crate::config::providers::stored(db)?,
                        instance,
                    )?;
                    ensure!(
                        crate::config::providers::modes(&driver)
                            .contains(&required(&entry.intent, "runtimeMode")?),
                        "Incompatible runtime mode"
                    );
                    let run = find_mut(&mut self.0, "runs", run)?;
                    run["modelSelection"] = selection.clone();
                    run["providerInstanceId"] = json!(instance);
                }
                let at = now();
                for name in ["messages", "turnItems"] {
                    let record = self
                        .rows_mut(name)
                        .iter_mut()
                        .find(|v| v["id"] == key || v["messageId"] == key)
                        .context("Missing queued message")?;
                    record["text"] = json!(text);
                    record["attachments"] = attachments.clone();
                    record["updatedAt"] = json!(at);
                    if let Some(context) = &context {
                        record["context"] = context.clone();
                    }
                }
                Ok(())
            }
            _ => bail!("Unknown queue command"),
        }
    }

    pub fn reserve_steer(
        &mut self,
        db: &Connection,
        run: &str,
        target: &str,
        promoted: bool,
    ) -> Result<()> {
        let active = self.row("runs", target)?;
        let row = self.row("runs", run)?;
        ensure!(
            active["status"] == "running" && row["status"] == "queued",
            "An active turn is required for steering"
        );
        ensure!(
            active["modelSelection"] == row["modelSelection"],
            "Use the active model when steering"
        );
        ensure!(
            !self
                .rows("messages")
                .iter()
                .any(|m| m["runId"] == run && m["scheduledTaskId"].is_string()),
            "Scheduled messages require their own turn"
        );
        ensure!(
            row["freshContext"] != true,
            "A fresh context needs its own turn"
        );
        let driver = crate::config::providers::driver(
            &crate::config::providers::stored(db)?,
            required(active, "providerInstanceId")?,
        )?;
        ensure!(
            driver == "codex",
            "This provider only supports queuing or interrupting"
        );
        let Some(mut entry) = self.queued(db)?.into_iter().find(|e| e.run == run) else {
            bail!("No such queued message")
        };
        ensure!(entry.intent.get("steerTo").is_none(), "Already steering");
        ensure!(
            entry.intent["outputSchema"].is_null() && entry.intent["strategy"].is_null(),
            "Steering cannot change workspaces or request structured output"
        );
        entry.intent["steerTo"] = json!(target);
        entry.intent["promoted"] = json!(promoted);
        db.execute(
            "UPDATE outbox SET started=-1,body=? WHERE run=?",
            (entry.intent.to_string(), run),
        )?;
        self.sync_queue(db)
    }

    pub fn release_steers(&mut self, db: &Connection, target: &str) -> Result<()> {
        for mut entry in self.queued(db)? {
            if entry.intent["steerTo"] != target {
                continue;
            }
            entry.intent.as_object_mut().unwrap().remove("steerTo");
            db.execute(
                "UPDATE outbox SET started=-1,body=? WHERE run=?",
                (entry.intent.to_string(), &entry.run),
            )?;
        }
        Ok(())
    }

    pub fn accept_steer(&mut self, db: &Connection, target: &str, run: &str) -> Result<()> {
        let entry = self
            .queued(db)?
            .into_iter()
            .find(|e| e.run == run && e.intent["steerTo"] == target)
            .context("Missing steering request")?;
        let record = self.row("runs", target)?.clone();
        let message = required(self.row("runs", run)?, "userMessageId")?.to_owned();
        let item = self
            .rows("turnItems")
            .iter()
            .find(|item| item["messageId"] == message)
            .context("Missing steering item")?
            .clone();
        let mut fields = json!({"type":"user_message","createdBy":"user","creationSource":item["creationSource"],
            "messageId":message,"text":item["text"],"attachments":item["attachments"],
            "inputIntent":if entry.intent["promoted"]==true{"promoted_queued_to_steer"}else{"steer"}});
        if let Some(context) = item.get("context") {
            fields["context"] = context.clone();
        }
        let user = find_mut(&mut self.0, "messages", &message)?;
        user["runId"] = json!(target);
        user["nodeId"] = record["rootNodeId"].clone();
        self.rows_mut("runs").retain(|r| r["id"] != run);
        for name in ["nodes", "turnItems"] {
            self.rows_mut(name).retain(|n| n["runId"] != run);
        }
        self.item(target, required(&item, "id")?, "completed", fields)?;
        db.execute("DELETE FROM outbox WHERE run=?", [run])?;
        self.sync_queue(db)
    }
}

pub(super) fn validate_message(db: &Connection, text: &str, attachments: &[Value]) -> Result<()> {
    ensure!(
        !text.trim().is_empty() || !attachments.is_empty(),
        "Empty message"
    );
    ensure!(
        text.len() <= 1024 * 1024 && attachments.len() <= 32,
        "Message is too large"
    );
    for attachment in attachments {
        let key = required(attachment, "id")?;
        let raw: String = db
            .query_row("SELECT metadata FROM attachments WHERE id=?", [key], |r| {
                r.get(0)
            })
            .context("Missing attachment. Upload the file before sending.")?;
        let record: Value = serde_json::from_str(&raw)?;
        for field in ["id", "type", "name", "mimeType", "sizeBytes"] {
            ensure!(
                attachment[field] == record[field],
                "Attachment metadata does not match"
            );
        }
    }
    Ok(())
}

impl Projection {
    pub(crate) fn hold_queue(&mut self, db: &Connection) -> Result<()> {
        let thread = required(&self.0["thread"], "id")?;
        db.execute(
            "UPDATE outbox SET started=-1 WHERE thread=? AND started=0",
            [thread],
        )?;
        if self.0["thread"]["limitRecovery"].is_object() {
            self.0["thread"]["limitRecovery"]["autoResume"] = json!(false);
        }
        self.sync_queue(db)
    }
}
