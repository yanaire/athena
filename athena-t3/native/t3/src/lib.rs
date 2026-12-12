//! Current T3 thread projection → Athena's in-process, UI-independent host port.
use anyhow::{Context, Result};
pub use athena_t3_native::*;
use serde_json::json;
use std::path::Path;
use t3_server::Workspace;

struct Lookup(Workspace);

impl ThreadLookup for Lookup {
    fn lookup<'a>(&'a self, thread: &'a str) -> Projection<'a> {
        Box::pin(async move {
            let detail = self
                .0
                .call(
                    "orchestration.getThreadProjection",
                    json!({"threadId":thread}),
                )
                .await?;
            let row = &detail["thread"];
            let active_runs = detail["runs"]
                .as_array()
                .context("Missing T3 thread runs.")?
                .iter()
                .filter(|r| {
                    r["completedAt"].is_null()
                        && matches!(r["status"].as_str(), Some("running" | "waiting"))
                })
                .filter_map(|r| r["id"].as_str().map(ToOwned::to_owned))
                .collect();
            Ok(ThreadState {
                id: row["id"]
                    .as_str()
                    .context("Missing T3 thread.")?
                    .to_string(),
                archived: !row["archivedAt"].is_null(),
                deleted: !row["deletedAt"].is_null(),
                normal_mode: row["interactionMode"] == "default",
                active_runs,
            })
        })
    }
}

/// The window passes the selected thread, its own workspace handle and the
/// Athena data home. No grant, command, profile or path is model-provided.
pub async fn bind(workspace: Workspace, home: &Path, thread: &str) -> Result<ThreadResearch> {
    ThreadResearch::bind(Lookup(workspace), home, thread).await
}
