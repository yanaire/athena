use super::*;
use crate::required;

pub(crate) fn values<'a>(p: &'a Value, key: &str) -> &'a [Value] {
    p[key].as_array().map(Vec::as_slice).unwrap_or_default()
}

pub(super) fn find_mut<'a>(p: &'a mut Value, field: &str, key: &str) -> Result<&'a mut Value> {
    p[field]
        .as_array_mut()
        .context("Invalid projection")?
        .iter_mut()
        .find(|row| row["id"] == key)
        .with_context(|| format!("Missing {field} record"))
}

impl Projection {
    pub(crate) fn add(&mut self, field: &str, value: Value) {
        self.0[field]
            .as_array_mut()
            .expect("projection array")
            .push(value);
    }

    pub fn rows(&self, field: &str) -> &[Value] {
        values(&self.0, field)
    }
    pub fn rows_mut(&mut self, field: &str) -> &mut Vec<Value> {
        self.0[field].as_array_mut().expect("projection array")
    }
    pub fn row(&self, field: &str, key: &str) -> Result<&Value> {
        self.rows(field)
            .iter()
            .find(|r| r["id"] == key)
            .with_context(|| format!("Missing {field} record"))
    }

    pub fn sync_visible(&mut self) {
        let mut items = self
            .rows("visibleTurnItems")
            .iter()
            .filter(|row| row["visibility"] == "inherited")
            .cloned()
            .collect::<Vec<_>>();
        let base = items.len();
        items.extend(self.rows("turnItems").iter().enumerate().map(|(index,item)|{
            json!({"position":index+base,"visibility":"local","sourceThreadId":item["threadId"],
                "sourceItemId":item["id"],"item":item})
        }));
        self.0["visibleTurnItems"] = Value::Array(items);
    }

    pub fn item(&mut self, run: &str, key: &str, status: &str, fields: Value) -> Result<()> {
        let at = now();
        let terminal = matches!(status, "completed" | "cancelled" | "failed" | "interrupted");
        let mut item = if let Ok(previous) = self.row("turnItems", key) {
            previous.clone()
        } else {
            let record = self.row("runs", run)?;
            let base = record["ordinal"].as_u64().context("Missing ordinal")? * 1_000_000;
            let offset = self
                .rows("turnItems")
                .iter()
                .filter(|i| i["runId"] == run)
                .count() as u64
                + 1;
            json!({"threadId":self.0["thread"]["id"],"id":key,"runId":run,"nodeId":record["rootNodeId"],
                "providerThreadId":record["providerThreadId"],"providerTurnId":null,"nativeItemRef":null,
                "parentItemId":null,"ordinal":base+offset,"title":null,"startedAt":at})
        };
        item["status"] = json!(status);
        item["updatedAt"] = json!(at);
        item["completedAt"] = if terminal { json!(at) } else { Value::Null };
        item.as_object_mut()
            .unwrap()
            .extend(fields.as_object().context("Invalid item")?.clone());
        if let Some(plan_id) = item["planId"]
            .as_str()
            .filter(|_| matches!(item["type"].as_str(), Some("proposed_plan" | "todo_list")))
        {
            let status = if item["type"] == "proposed_plan" {
                "draft"
            } else if values(&item, "steps")
                .iter()
                .all(|v| v["status"] == "completed")
            {
                "completed"
            } else {
                "active"
            };
            let mut plan = json!({"id":plan_id,"threadId":item["threadId"],"runId":run,"nodeId":item["nodeId"],"status":status,"kind":item["type"]});
            for field in ["markdown", "steps", "explanation"] {
                if let Some(value) = item.get(field) {
                    plan[field] = value.clone();
                }
            }
            if let Ok(existing) = find_mut(&mut self.0, "plans", plan_id) {
                *existing = plan;
            } else {
                self.add("plans", plan);
            }
        }
        if let Ok(previous) = find_mut(&mut self.0, "turnItems", key) {
            *previous = item;
        } else {
            self.add("turnItems", item);
            self.rows_mut("turnItems")
                .sort_by_key(|r| r["ordinal"].as_u64());
        }
        Ok(())
    }

    pub fn enqueue(&mut self, db: &Connection, input: &Value, strategy: &Value) -> Result<String> {
        let prepared = crate::guest::prepare(self, input)?;
        let input = prepared.as_ref().unwrap_or(input);
        let text = input["text"].as_str().context("Missing message")?;
        let thread = required(&self.0["thread"], "id")?.to_owned();
        ensure!(
            !crate::peer::handoff::read_only(&self.0["thread"]),
            "This thread is moving or has moved. Continue in the destination environment."
        );
        if self.0["thread"]["handoff"]["state"] == "pending" {
            self.0["thread"].as_object_mut().unwrap().remove("handoff");
            records::delete(db, "moves", &thread)?;
        }
        let mut message = input["messageId"]
            .as_str()
            .map(String::from)
            .unwrap_or_else(id);
        if message.is_empty() {
            message = id();
        }
        ensure!(
            self.row("messages", &message).is_err(),
            "Message ID already in use"
        );
        ensure!(
            self.0["thread"]["archivedAt"].is_null(),
            "Unarchive the thread first"
        );
        let attachments = input["attachments"].as_array().cloned().unwrap_or_default();
        super::queue::validate_message(db, text, &attachments)?;
        let mode = input["dispatchMode"]["type"]
            .as_str()
            .unwrap_or("start_immediately");
        let pending = self
            .rows("runs")
            .iter()
            .filter(|r| r["completedAt"].is_null())
            .count();
        ensure!(pending < 32, "Too many pending messages");
        ensure!(
            matches!(
                mode,
                "start_immediately" | "queue_after_active" | "defer_start"
            ),
            "Active steering is unavailable for this provider"
        );
        let selection = input
            .get("modelSelection")
            .filter(|v| v.is_object())
            .unwrap_or(&self.0["thread"]["modelSelection"])
            .clone();
        let provider = required(&selection, "instanceId")?;
        required(&selection, "model")?;
        let settings = crate::config::providers::stored(db)?;
        let driver = crate::config::providers::driver(&settings, provider)?;
        let runtime = required(&self.0["thread"], "runtimeMode")?;
        crate::policy::check_mode(runtime)?;
        ensure!(
            crate::config::providers::modes(&driver).contains(&runtime),
            "Unsupported runtime mode for this provider"
        );
        if input.get("outputSchema").is_some() && !input["outputSchema"].is_null() {
            let schema = &input["outputSchema"];
            ensure!(
                schema.is_object() && schema.to_string().len() <= 64 * 1024,
                "Provide a JSON Schema object under 64 KiB"
            );
            jsonschema::validator_for(schema)
                .map_err(|_| anyhow::anyhow!("Invalid output schema"))?;
        }
        let run = id();
        let node = id();
        let at = now();
        let ordinal = self
            .rows("runs")
            .iter()
            .filter_map(|r| r["ordinal"].as_u64())
            .max()
            .unwrap_or(0)
            + 1;
        if ordinal == 1
            && !flag(&self.0["thread"], "titleRenamed")
            && matches!(
                self.0["thread"]["title"].as_str(),
                Some("New thread" | "새 대화")
            )
        {
            let line = text
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
                .unwrap_or("");
            if !line.is_empty() {
                self.0["thread"]["title"] = json!(line.chars().take(72).collect::<String>());
            }
        }
        self.0["thread"]["providerInstanceId"] = json!(provider);
        self.0["thread"]["modelSelection"] = selection.clone();
        self.0["thread"]["settledAt"] = Value::Null;
        self.0["thread"]["settledOverride"] = Value::Null;
        let held = mode == "defer_start";
        let waiting = pending > 0;
        let source = input["creationSource"].as_str().unwrap_or("web");
        let mut run_record = json!({"id":run,"threadId":thread,"ordinal":ordinal,"providerInstanceId":provider,
            "modelSelection":selection,"providerThreadId":null,"userMessageId":message,"rootNodeId":node,
            "activeAttemptId":null,"status":if waiting{"queued"}else{"preparing"},"queueHeld":held,"freshContext":flag(input,"freshContext"),
            "queuePosition":waiting.then_some(pending),"requestedAt":at,"startedAt":null,"completedAt":null,
            "checkpointId":null,"contextHandoffId":null});
        if strategy.is_object() {
            run_record["workspacePreparation"] = strategy.clone();
        }
        if input["outputSchema"].is_object() {
            run_record["outputSchema"] = input["outputSchema"].clone();
        }
        self.add("runs", run_record);
        self.add("nodes",json!({"id":node,"threadId":thread,"runId":run,"parentNodeId":null,"rootNodeId":node,
            "kind":"root_turn","status":"pending","countsForRun":true,"providerThreadId":null,"providerTurnId":null,
            "nativeItemRef":null,"runtimeRequestId":null,"checkpointScopeId":null,"startedAt":null,"completedAt":null}));
        let mut record = json!({"id":message,"threadId":thread,"runId":run,"nodeId":node,
            "createdBy":"user","creationSource":source,"role":"user","text":text,"attachments":attachments,
            "streaming":false,"createdAt":at,"updatedAt":at});
        let mut item = json!({"type":"user_message","createdBy":"user","creationSource":source,
            "messageId":message,"inputIntent":if waiting{"queued_turn"}else{"turn_start"},"freshContext":flag(input,"freshContext"),"text":text,"attachments":attachments});
        if source == "mcp" && input["createdBy"] == "agent" {
            record["createdBy"] = json!("agent");
            item["createdBy"] = json!("agent");
            if let Some(sender) = input.get("linkedSender").filter(|v| v.is_object()) {
                record["linkedSender"] = sender.clone();
                item["linkedSender"] = sender.clone();
            } else if let Some(sender) = input.get("senderThreadId") {
                record["senderThreadId"] = sender.clone();
                item["senderThreadId"] = sender.clone();
            }
        }
        if flag(input, "watchEvent")
            || input["workflowStep"].is_string()
                && self.0["thread"]["lineage"]["workflowStep"] == true
        {
            record["createdBy"] = json!("system");
            item["createdBy"] = json!("system");
        }
        if let Some(key) = input["scheduledTaskId"].as_str() {
            record["scheduledTaskId"] = json!(key);
            item["scheduledTaskId"] = json!(key);
            record["createdBy"] = json!("system");
            item["createdBy"] = json!("system");
        }
        if input["context"].is_object() {
            let context = super::composer::author_context(&record, &input["context"])?;
            record["context"] = context.clone();
            item["context"] = context;
        }
        self.add("messages", record);
        self.item(
            &run,
            &format!("turn-item:message:{message}"),
            "completed",
            item,
        )?;
        let intent = json!({"strategy":strategy,"outputSchema":input["outputSchema"],"fresh":flag(input,"freshContext"),"runtimeMode":self.0["thread"]["runtimeMode"],
            "interactionMode":self.0["thread"]["interactionMode"]});
        db.execute(
            "INSERT INTO outbox(run,thread,started,body) VALUES(?,?,?,?)",
            params![run, thread, if held { -1 } else { 0 }, intent.to_string()],
        )?;
        self.sync_queue(db)?;
        Ok(run)
    }

    pub fn begin(&mut self, run: &str) -> Result<()> {
        let at = now();
        let row = find_mut(&mut self.0, "runs", run)?;
        row["startedAt"] = json!(at);
        row["status"] = json!("running");
        row["queueHeld"] = json!(false);
        row["queuePosition"] = Value::Null;
        let key = required(row, "rootNodeId")?.to_string();
        let node = find_mut(&mut self.0, "nodes", &key)?;
        node["status"] = json!("running");
        node["startedAt"] = json!(at);
        for item in self.rows_mut("turnItems") {
            if item["runId"] == run && item["type"] == "user_message" {
                if item["status"] == "pending" && item["inputIntent"] == "queued_turn" {
                    item["status"] = json!("completed");
                    item["startedAt"] = json!(at);
                    item["completedAt"] = json!(at);
                    item["updatedAt"] = json!(at);
                }
                // A released message is now a live turn. The Rust clients
                // reserve queued_turn for held or removed prompts.
                item["inputIntent"] = json!("turn_start");
            }
        }
        Ok(())
    }

    pub fn assistant(&mut self, run: &str, key: &str, text: &str, streaming: bool) -> Result<()> {
        let at = now();
        if let Ok(row) = find_mut(&mut self.0, "messages", key) {
            row["text"] = json!(text);
            row["streaming"] = json!(streaming);
            row["updatedAt"] = json!(at);
        } else {
            let run_row = self.row("runs", run)?;
            self.add("messages",json!({"createdBy":"agent","creationSource":"provider","id":key,
                "threadId":self.0["thread"]["id"],"runId":run,"nodeId":run_row["rootNodeId"],
                "role":"assistant","text":text,"attachments":[],"streaming":streaming,"createdAt":at,"updatedAt":at}));
        }
        self.item(
            run,
            &format!("turn-item:message:{key}"),
            if streaming { "running" } else { "completed" },
            json!({"type":"assistant_message","messageId":key,"text":text,"streaming":streaming}),
        )
    }

    pub fn ask(&mut self, run: &str, key: &str, kind: &str, fields: Value) -> Result<()> {
        let at = now();
        let record = find_mut(&mut self.0, "runs", run)?;
        record["status"] = json!("waiting");
        let node = required(record, "rootNodeId")?.to_owned();
        let session = record["activeAttemptId"].as_str().unwrap_or(run).to_owned();
        let node_record = find_mut(&mut self.0, "nodes", &node)?;
        node_record["status"] = json!("waiting");
        node_record["runtimeRequestId"] = json!(key);
        self.add(
            "runtimeRequests",
            json!({"id":key,"nodeId":node,"providerTurnId":null,
            "nativeRequestRef":null,"kind":kind,"status":"pending",
            "responseCapability":{"type":"live","providerSessionId":session},
            "createdAt":at,"resolvedAt":null}),
        );
        self.item(run, key, "waiting", fields)
    }

    pub fn respond(&mut self, input: &Value) -> Result<()> {
        let key = required(input, "requestId")?;
        let item = self.row("turnItems", key)?;
        let run = required(item, "runId")?.to_string();
        let decision = input["decision"].as_str();
        if item["type"] == "user_input_request" {
            ensure!(
                input["answers"].is_object() || decision == Some("cancel"),
                "An answer is required"
            );
        } else {
            let decision = decision.context("Missing decision")?;
            ensure!(
                decision == "cancel"
                    || values(item, "options")
                        .iter()
                        .any(|o| o["decision"] == decision),
                "Decision was not offered by this provider"
            );
        }
        let req = find_mut(&mut self.0, "runtimeRequests", key)?;
        ensure!(req["status"] == "pending", "Request is no longer pending");
        let at = now();
        req["status"] = json!("resolved");
        req["resolvedAt"] = json!(at);
        for field in ["decision", "answers", "feedback"] {
            if let Some(v) = input.get(field) {
                req[field] = v.clone();
            }
        }
        let node = required(req, "nodeId")?.to_string();
        let node = find_mut(&mut self.0, "nodes", &node)?;
        node["runtimeRequestId"] = Value::Null;
        node["status"] = json!("running");
        find_mut(&mut self.0, "runs", &run)?["status"] = json!("running");
        self.item(&run, key, "completed", json!({}))
    }

    pub(crate) fn submit_output(&mut self, run: &str, value: &Value) -> Result<()> {
        let row = find_mut(&mut self.0, "runs", run)?;
        let schema = row
            .get("outputSchema")
            .context("This turn did not request structured output")?;
        ensure!(
            row["completedAt"].is_null() && row["output"].is_null(),
            "The run has already ended or returned output"
        );
        ensure!(value.to_string().len() <= 512 * 1024, "Output too large");
        let validator = jsonschema::validator_for(schema)
            .map_err(|_| anyhow::anyhow!("Invalid output schema"))?;
        if let Err(e) = validator.validate(value) {
            bail!(
                "Value at {} does not match the requested output schema",
                e.instance_path()
            );
        }
        row["output"] = json!({"value":value,"submittedAt":now()});
        Ok(())
    }

    pub fn finish(
        &mut self,
        db: &Connection,
        run: &str,
        status: &str,
        reason: Option<&str>,
    ) -> Result<()> {
        if status == "completed"
            && self.row("runs", run)?["outputSchema"].is_object()
            && self.row("runs", run)?["output"].is_null()
            && let Some(last) = self
                .rows("messages")
                .iter()
                .rev()
                .find(|m| m["runId"] == run && m["role"] == "assistant")
            && let Some(text) = last["text"].as_str()
            && let Ok(value) = serde_json::from_str(
                text.trim()
                    .trim_start_matches("\x60\x60\x60json")
                    .trim_end_matches("\x60\x60\x60")
                    .trim(),
            )
        {
            let _ = self.submit_output(run, &value);
        }
        if records::delete(db, "settle-after", run)?
            && status == "completed"
            && !self
                .rows("runs")
                .iter()
                .any(|r| r["id"] != run && r["completedAt"].is_null())
        {
            crate::settlement::settle(&mut self.0["thread"], json!(now()));
        }
        let row = find_mut(&mut self.0, "runs", run)?;
        ensure!(row["completedAt"].is_null(), "Turn already ended");
        let at = now();
        row["status"] = json!(status);
        row["completedAt"] = json!(at);
        row["queuePosition"] = Value::Null;
        let node_id = required(row, "rootNodeId")?.to_string();
        let node = find_mut(&mut self.0, "nodes", &node_id)?;
        node["status"] = json!(status);
        node["completedAt"] = json!(at);
        node["runtimeRequestId"] = Value::Null;
        for req in self.rows_mut("runtimeRequests") {
            if req["nodeId"] == node_id && req["status"] == "pending" {
                req["status"] = json!("cancelled");
                req["resolvedAt"] = json!(at);
            }
        }
        for entry in self.rows_mut("messages") {
            if entry["runId"] == run {
                entry["streaming"] = json!(false);
            }
        }
        self.end_provider_tasks(db, run, status)?;
        for item in self.rows_mut("turnItems") {
            if item["runId"] != run
                || !item["completedAt"].is_null()
                || (item["type"] == "subagent" && item["origin"] == "app_owned")
            {
                continue;
            }
            if item["handoffStatus"] == "pending" {
                if status == "completed" {
                    continue;
                }
                item["handoffStatus"] = json!("cancelled");
            }
            if item["linkStatus"] == "pending" {
                if status == "completed" {
                    continue;
                }
                item["linkStatus"] = json!("cancelled");
            }
            if item["type"] == "secret_request" {
                item["secretStatus"] = json!("cancelled");
            }
            if item.get("streaming").is_some() {
                item["streaming"] = json!(false);
            }
            item["status"] = json!(
                if status == "completed" && item["origin"] == "provider_native" {
                    "interrupted"
                } else {
                    status
                }
            );
            item["completedAt"] = json!(at);
            item["updatedAt"] = json!(at);
        }
        if let Some(reason) = reason {
            let reason = reason.chars().take(2000).collect::<String>();
            self.item(run,&id(),"failed",json!({"type":"error","title":"Turn ended",
                "failure":{"class":"provider_error","message":reason,"code":null,"retryable":null}}))?;
        }
        crate::schedule::finish(db, self, run, status, reason)?;
        crate::mcp::finish_child(db, self, run, status)?;
        self.complete_transfers(run, status);
        db.execute("DELETE FROM outbox WHERE run=?", [run])?;
        self.release_steers(db, run)?;
        self.sync_queue(db)?;
        Ok(())
    }
}
