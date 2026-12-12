//! One-way import of a *standalone* T3 v2 database snapshot. Only the selected
//! project's history crosses this boundary. No event replay, credentials,
//! executable project scripts, live sessions or pending jobs are imported.
use super::*;
use rusqlite::OpenFlags;

const PARTS: &[(&str, &str)] = &[
    ("runs", "runs"),
    ("attempts", "run_attempts"),
    ("nodes", "nodes"),
    ("subagents", "subagents"),
    ("providerSessions", "provider_sessions"),
    ("providerThreads", "provider_threads"),
    ("providerTurns", "provider_turns"),
    ("runtimeRequests", "runtime_requests"),
    ("messages", "messages"),
    ("plans", "plans"),
    ("turnItems", "turn_items"),
    ("checkpointScopes", "checkpoint_scopes"),
    ("checkpoints", "checkpoints"),
    ("contextHandoffs", "context_handoffs"),
    ("contextTransfers", "context_transfers"),
];

fn snapshot(path: &Path) -> Result<Connection> {
    let file = path.canonicalize().context("Missing T3 snapshot")?;
    if let Some(home) = std::env::home_dir() {
        let live = home.join(".t3/userdata");
        ensure!(
            !file.starts_with(live.canonicalize().unwrap_or(live)),
            "Use an offline copy of the T3 database"
        );
    }
    for sidecar in ["-wal", "-journal"] {
        let mut p = file.as_os_str().to_owned();
        p.push(sidecar);
        ensure!(
            !Path::new(&p).metadata().is_ok_and(|m| m.len() > 0),
            "Use a standalone SQLite backup without pending sidecars"
        );
    }
    let mut uri =
        url::Url::from_file_path(&file).map_err(|_| anyhow::anyhow!("Invalid snapshot path"))?;
    uri.set_query(Some("mode=ro&immutable=1"));
    let db = Connection::open_with_flags(
        uri.as_str(),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
    )?;
    db.execute_batch("PRAGMA trusted_schema=OFF;PRAGMA query_only=ON;")?;
    Ok(db)
}

fn part(db: &Connection, table: &str, thread: &str) -> Result<Vec<Value>> {
    let condition = if table == "context_transfers" {
        "source_thread_id=?1 OR target_thread_id=?1"
    } else {
        "thread_id=?1"
    };
    // Table names come exclusively from PARTS.
    let mut stmt=db.prepare_cached(&format!("SELECT payload_json FROM orchestration_v2_projection_{table} WHERE {condition} ORDER BY rowid"))?;
    let rows = stmt.query_map([thread], |r| r.get::<_, String>(0))?;
    rows.map(|row| {
        let value = serde_json::from_str::<Value>(&row?)?;
        ensure!(value.is_object(), "Invalid record in {table}");
        Ok(value)
    })
    .collect()
}

fn detach(p: &mut Projection) -> Result<()> {
    let at = json!(now());
    p.0["thread"]["activeProviderThreadId"] = Value::Null;
    for link in p.0["thread"]["pullRequests"]
        .as_array_mut()
        .into_iter()
        .flatten()
    {
        if let Some(watch) = link.as_object_mut().and_then(|v| v.remove("watch")) {
            link["endedWatch"] = watch;
        }
    }
    // Imported agent permissions never carry over to a new execution.
    p.0["thread"]["runtimeMode"] = json!("approval-required");
    for field in ["runs", "nodes", "attempts", "providerTurns", "turnItems"] {
        for row in p.rows_mut(field) {
            if row["completedAt"].is_null()
                && matches!(
                    row["status"].as_str(),
                    Some(
                        "pending"
                            | "starting"
                            | "queued"
                            | "preparing"
                            | "running"
                            | "waiting"
                            | "in_progress"
                    )
                )
            {
                row["status"] = json!("interrupted");
                row["completedAt"] = at.clone();
                if field == "runs" {
                    row["queuePosition"] = Value::Null;
                    row["queueHeld"] = json!(false);
                }
                if field == "nodes" {
                    row["runtimeRequestId"] = Value::Null;
                }
            }
            if row["streaming"] == true {
                row["streaming"] = json!(false);
            }
        }
    }
    for row in p.rows_mut("messages") {
        row["streaming"] = json!(false);
    }
    for row in p.rows_mut("runtimeRequests") {
        if row["status"] == "pending" {
            row["status"] = json!("cancelled");
            row["resolvedAt"] = at.clone();
        }
    }
    for row in p.rows_mut("providerSessions") {
        row["status"] = json!("stopped");
    }
    for row in p.rows_mut("checkpoints") {
        row["status"] = json!("missing");
    }
    for field in ["runs", "turnItems"] {
        p.rows_mut(field).sort_by_key(|r| r["ordinal"].as_u64());
    }
    p.rows_mut("messages")
        .sort_by(|a, b| a["createdAt"].as_str().cmp(&b["createdAt"].as_str()));
    p.sync_visible();
    Ok(())
}

pub(super) fn history(tx: &Transaction<'_>, file: &Path, cwd: &str) -> Result<()> {
    let existing: i64 = tx.query_row("SELECT COUNT(*) FROM projects", [], |r| r.get(0))?;
    ensure!(
        existing == 0,
        "Import requires a new T3 Code profile. Your existing data is unchanged."
    );
    let source = snapshot(file)?;
    let mut projects = source.prepare(
        "SELECT project_id,title,workspace_root FROM projection_projects
        WHERE deleted_at IS NULL ORDER BY workspace_root=? DESC,updated_at DESC",
    )?;
    let mut rows = projects.query([cwd])?;
    let (project_id, title): (String, String) = loop {
        let row = rows
            .next()?
            .context("No matching project in the supplied T3 snapshot")?;
        let workspace = row.get::<_, String>(2)?;
        let path = Path::new(&workspace);
        if path == Path::new(cwd)
            || (path.is_absolute()
                && !workspace.starts_with("\\\\")
                && !workspace.starts_with("//")
                && path.canonicalize().is_ok_and(|p| p == Path::new(cwd)))
        {
            break (row.get(0)?, row.get(1)?);
        }
    };
    insert_project(tx, &project_id, Path::new(cwd), Some(&title))?;
    let mut stmt=source.prepare("SELECT thread_id,payload_json FROM orchestration_v2_projection_threads WHERE project_id=? AND deleted_at IS NULL ORDER BY created_at")?;
    let rows = stmt.query_map([&project_id], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    for row in rows {
        let (thread, data) = row?;
        let metadata: Value = serde_json::from_str(&data)?;
        ensure!(
            metadata["id"] == thread && metadata["projectId"] == project_id,
            "Inconsistent T3 snapshot"
        );
        required(&metadata, "title")?;
        let mut p = Projection(json!({"thread":metadata,"updatedAt":metadata["updatedAt"]}));
        for &(field, table) in PARTS {
            p.0[field] = Value::Array(part(&source, table, &thread)?);
        }
        detach(&mut p)?;
        p.insert(tx)?;
    }
    advance(tx)?;
    Ok(())
}
