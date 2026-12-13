use super::*;

mod working;

// Field names are the V2 on-disk / wire schema. Historical rows retain fields
// added by clients newer than this host when unrelated metadata changes.
pub(crate) struct Projection(pub Value);

// Preserve the existing diagnostic while distinguishing a missing projection
// from an unrelated query returning no rows (for example the revision read).
#[derive(Debug)]
struct ThreadLookup;

impl std::fmt::Display for ThreadLookup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Unknown thread")
    }
}

impl Projection {
    pub(crate) fn is_missing(error: &anyhow::Error) -> bool {
        error.is::<ThreadLookup>()
            && matches!(
                error.downcast_ref::<rusqlite::Error>(),
                Some(rusqlite::Error::QueryReturnedNoRows)
            )
    }

    pub fn new(thread: &str, project: &str, input: &Value) -> Result<Self> {
        crate::policy::check_mode(required(input, "runtimeMode")?)?;
        let selection = &input["modelSelection"];
        let instance = selection["instanceId"]
            .as_str()
            .or_else(|| selection["provider"].as_str())
            .context("Model selection requires a provider")?;
        required(selection, "model")?;
        let at = now();
        let mut metadata = json!({"createdBy":input["createdBy"].as_str().unwrap_or("user"),
            "creationSource":input["creationSource"].as_str().unwrap_or("web"),
            "id":thread,"projectId":project,"title":required(input,"title")?,
            "providerInstanceId":instance,"modelSelection":selection,
            "runtimeMode":required(input,"runtimeMode")?,"interactionMode":required(input,"interactionMode")?,
            "branch":input["branch"],"worktreePath":input["worktreePath"],"pullRequests":[],
            "activeProviderThreadId":null,"lineage":{"parentThreadId":null,"relationshipToParent":null,"rootThreadId":thread},
            "forkedFrom":null,"createdAt":at,"updatedAt":at,"archivedAt":null,"settledOverride":null,
            "settledAt":null,"snoozedUntil":null,"snoozedAt":null,"lastVisitedAt":null,"deletedAt":null});
        if let Some(overrides) = input.get("toolOverrides") {
            metadata["toolOverrides"] = crate::mcp::settings::switches(overrides)?;
        }
        Ok(Self(
            json!({"thread":metadata,"runs":[],"attempts":[],"nodes":[],"subagents":[],
            "providerSessions":[],"providerThreads":[],"providerTurns":[],"runtimeRequests":[],
            "messages":[],"plans":[],"turnItems":[],"checkpointScopes":[],"checkpoints":[],
            "contextHandoffs":[],"contextTransfers":[],"visibleTurnItems":[],"updatedAt":at}),
        ))
    }

    pub fn load(db: &Connection, thread: &str) -> Result<Self> {
        let data:String=db.query_row("SELECT threads.data FROM threads JOIN projects ON threads.project=projects.id
            WHERE threads.id=? AND summary->>'deletedAt' IS NULL AND projects.data->>'deletedAt' IS NULL",[thread],|r|r.get(0))
            .context(ThreadLookup)?;
        Ok(Self(serde_json::from_str(&data)?))
    }

    pub fn insert(&self, db: &Connection) -> Result<()> {
        let thread = &self.0["thread"];
        if crate::policy::active().is_some() {
            crate::policy::check_mode(required(thread, "runtimeMode")?)?;
            let settings = crate::config::providers::stored(db)?;
            let instance = required(thread, "providerInstanceId")?;
            let driver = settings["providerInstances"][instance]["driver"]
                .as_str()
                .unwrap_or(instance);
            crate::policy::check_driver(driver)?;
        }
        db.execute(
            "INSERT INTO threads(id,project,data,summary) VALUES(?,?,?,?)",
            params![
                required(thread, "id")?,
                required(thread, "projectId")?,
                self.0.to_string(),
                self.summary().to_string()
            ],
        )?;
        Ok(())
    }

    pub fn save(&mut self, db: &Connection) -> Result<()> {
        self.0["thread"]["updatedAt"] = json!(now());
        self.save_preserving_activity(db)
    }

    /// Commit a revision with the activity timestamp chosen by the command.
    /// Retaining it also preserves sidebar order and startup selection.
    pub(crate) fn save_preserving_activity(&mut self, db: &Connection) -> Result<()> {
        if !self.0["thread"]["archivedAt"].is_null()
            || !self.0["thread"]["deletedAt"].is_null()
            || crate::peer::handoff::read_only(&self.0["thread"])
        {
            crate::guest::close(db, self)?;
        }
        self.sync_visible();
        self.0["updatedAt"] = self.0["thread"]["updatedAt"].clone();
        let n = db.execute(
            "UPDATE threads SET data=?,summary=? WHERE id=?",
            params![
                self.0.to_string(),
                self.summary().to_string(),
                required(&self.0["thread"], "id")?
            ],
        )?;
        ensure!(n == 1, "Unknown thread");
        Ok(())
    }

    pub(crate) fn summary(&self) -> Value {
        let mut row = self.0["thread"].clone();
        let items = |key: &str| {
            self.0[key]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default()
        };
        let runs = items("runs");
        let active = runs.iter().rev().find(|run| {
            matches!(
                run["status"].as_str(),
                Some("preparing" | "starting" | "running" | "waiting")
            )
        });
        let latest = active.or_else(|| runs.last());
        let messages = items("messages");
        let last_user = messages
            .iter()
            .rev()
            .find(|m| m["role"] == "user")
            .map(|m| &m["createdAt"]);
        let last_message=messages.last().map(|m|json!({"id":m["id"],"role":m["role"],
            "text":m["text"].as_str().unwrap_or_default().chars().take(512).collect::<String>(),"updatedAt":m["updatedAt"]}));
        let pending=items("runtimeRequests").iter().rev().find(|r|r["status"]=="pending").map(|r|json!({
            "id":r["id"],"kind":r["kind"],"createdAt":r["createdAt"]})).or_else(||{
                let item=items("turnItems").iter().rev().take_while(|v|v["type"]!="user_message").find(|i|
                    i["completedAt"].is_null() && (i["type"]=="link_request"&&i["linkStatus"]=="pending"
                    ||i["type"]=="secret_request"&&i["secretStatus"]=="pending"))?;
                Some(json!({"id":item["id"],"kind":"user_input","userOnly":true,"createdAt":item["startedAt"]}))
            });
        let mut background = items("subagents")
            .iter()
            .filter(|t| t["completedAt"].is_null())
            .map(|t| {
                let mut v = json!({"taskId":t["id"],"kind":"subagent"});
                for key in ["childThreadId", "providerInstanceId"] {
                    if t[key].is_string() {
                        v[key] = t[key].clone();
                    }
                }
                if let Some(title) = t["title"].as_str().filter(|s| !s.trim().is_empty()) {
                    v["description"] = json!(title);
                }
                v
            })
            .collect::<Vec<_>>();
        background.extend(items("turnItems").iter().filter(|v|v["backgroundTaskId"].is_string()&&v["completedAt"].is_null()&&v["awaited"]==true)
            .map(|v|json!({"kind":"command","taskId":v["backgroundTaskId"],"itemId":v["id"],"runId":v["runId"],"awaited":true})));
        if let Some(guest) = row.get("guestShare").filter(|v| v.is_object()) {
            let pending = guest["messages"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|v| v["status"] == "pending")
                .count();
            row["pendingGuestMessageCount"] = json!(pending);
        }
        if !background.is_empty() {
            row["pendingBackgroundTasks"] = json!(background);
        }
        let summary = json!({"latestRunId":latest.map(|r|&r["id"]),"latestRunRequestedAt":latest.map(|r|&r["requestedAt"]),
            "latestRunStartedAt":latest.map(|r|&r["startedAt"]),"latestRunCompletedAt":latest.map(|r|&r["completedAt"]),
            "activeRunId":active.map(|r|&r["id"]),"activityRunStartedAt":active.map(|r|&r["startedAt"]),
            "activityRunStatus":active.map(|r|&r["status"]),"status":latest.and_then(|r|r["status"].as_str()).unwrap_or("idle"),
            "pendingRuntimeRequest":pending,"latestVisibleMessage":last_message,"latestUserMessageAt":last_user,
            "latestUserAuthoredMessageAt":last_user,"hasActionableProposedPlan":items("plans").iter().any(|p|p["status"]=="draft"&&latest.is_some_and(|r|p["runId"]==r["id"])),
            "itemCount":items("turnItems").len(),"visibleItemCount":items("visibleTurnItems").len()});
        let running = working::running_subagents(&self.0, latest);
        let pending_subagent = row["pendingBackgroundTasks"]
            .as_array()
            .is_some_and(|tasks| tasks.iter().any(|task| task["kind"] == "subagent"));
        let fields = row.as_object_mut().unwrap();
        // Older clients count pending subagents when the field is absent.
        // A pending delivery without active work therefore needs an explicit zero.
        if running > 0 || pending_subagent {
            fields.insert("runningSubagentCount".into(), json!(running));
        } else {
            fields.remove("runningSubagentCount");
        }
        // The full projection retains [] after removal; the shell omits empty tags.
        if fields
            .get("tags")
            .and_then(Value::as_array)
            .is_some_and(Vec::is_empty)
        {
            fields.remove("tags");
        }
        fields.extend(summary.as_object().unwrap().clone());
        row
    }
}

#[cfg(test)]
mod working_tests;
