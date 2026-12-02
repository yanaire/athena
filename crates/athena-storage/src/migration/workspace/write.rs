//! Transactional projection into existing native tables and exact ownership records.

use super::{hash, integrity, rows, source::Capture};
use crate::{
    decode_error, desktop::insert_session, migration::pi_archive, publication, sql_error, Result,
};
use athena_core::EngineError;
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde_json::json;
use std::collections::BTreeMap;

fn in_use() -> EngineError {
    EngineError::new(
        "migration_in_use",
        "Imported items have native changes or dependent work. The workspace and backup were preserved.",
    )
}

fn id(run: &str, kind: &str, key: &str) -> String {
    format!(
        "legacy-{kind}-{}",
        hash(json!([run, kind, key]).to_string())
    )
}

fn track(
    db: &Connection,
    run: &str,
    kind: &str,
    key: &str,
    reference: &str,
    digest: Option<&str>,
) -> Result<()> {
    db.execute(
        "INSERT INTO migration_items VALUES(?1,?2,?3,?4,?5)",
        params![run, id(run, kind, key), kind, reference, digest],
    )
    .map_err(sql_error)?;
    Ok(())
}

pub(super) fn import(tx: &Transaction<'_>, run: &str, captured: Capture) -> Result<()> {
    let mut projects = BTreeMap::new();
    let mut sessions = BTreeMap::new();
    let mut first_sessions = BTreeMap::new();
    let first_project = captured
        .projects
        .first()
        .map(|row| id(run, "project", &row.id));

    for row in captured.projects {
        let project = id(run, "project", &row.id);
        tx.execute(
            "INSERT INTO desktop_projects(id,name) VALUES(?1,?2)",
            params![project, row.name],
        )
        .map_err(sql_error)?;
        track(
            tx,
            run,
            "project",
            &row.source_key,
            &project,
            Some(&hash(&row.name)),
        )?;

        // Keep the imported roster isolated from automatically seeded worker profiles.
        tx.execute(
            "INSERT INTO bot_roster_initialized(project) VALUES(?1)",
            [&project],
        )
        .map_err(sql_error)?;
        track(tx, run, "roster", &row.source_key, &project, None)?;
        insert_bot(tx, &project, "chief", "Chief", "overall",
            "Coordinate the research objective and report conclusions supported by the recorded evidence.", true)?;
        track(
            tx,
            run,
            "bot",
            &row.source_key,
            &json!([project, "chief"]).to_string(),
            None,
        )?;
        projects.insert(row.id, project);
    }

    for row in captured.sessions {
        let project = projects.get(&row.project).ok_or_else(integrity)?;
        let session = id(run, "session", &row.id);
        insert_session(tx, project, &session, &row.name)?;
        track(
            tx,
            run,
            "session",
            &row.source_key,
            &session,
            Some(&hash(&row.name)),
        )?;
        first_sessions
            .entry(project.as_str())
            .or_insert_with(|| session.clone());
        sessions.insert(row.id, session);
    }

    for row in captured.trees {
        let project = projects.get(&row.project).ok_or_else(integrity)?;
        let source_session = hash(&row.id);
        let archive =
            pi_archive::import_projection(tx, project, &source_session, &row.receipt, &row.bytes)?;
        for branch in archive.branches {
            track(
                tx,
                run,
                "branch",
                &json!([row.source_key, branch.ordinal]).to_string(),
                &branch.session_id,
                Some(&row.receipt.sha256),
            )?;
            first_sessions.entry(project).or_insert(branch.session_id);
        }
    }

    for (project, session) in &first_sessions {
        tx.execute(
            "UPDATE desktop_projects SET active_session=?2 WHERE id=?1",
            params![project, session],
        )
        .map_err(sql_error)?;
    }
    if let Some(first_project) = first_project {
        tx.execute(
            "UPDATE desktop_selection SET project=?1 WHERE singleton=1 AND project IS NULL",
            [first_project],
        )
        .map_err(sql_error)?;
    }

    for row in captured.bots {
        let project = projects.get(&row.project).ok_or_else(integrity)?;
        let bot = id(run, "bot", &json!([row.project, row.id]).to_string());
        insert_bot(
            tx,
            project,
            &bot,
            &row.name,
            &row.role,
            &row.instructions,
            false,
        )?;
        track(
            tx,
            run,
            "bot",
            &row.source_key,
            &json!([project, bot]).to_string(),
            None,
        )?;
        if !row.memory.is_empty() {
            tx.execute(
                "INSERT INTO bot_memory(project,bot,body) VALUES(?1,?2,?3)",
                params![project, bot, row.memory],
            )
            .map_err(sql_error)?;
            track(
                tx,
                run,
                "bot-memory",
                &row.source_key,
                &json!([project, bot]).to_string(),
                Some(&hash(row.memory)),
            )?;
        }
    }

    for row in captured.notes {
        let project = projects.get(&row.project).ok_or_else(integrity)?;
        let session = match row.session {
            Some(session) => sessions.get(&session).ok_or_else(integrity)?,
            None => match first_sessions.get(project.as_str()) {
                Some(session) => session,
                None => {
                    let session = id(run, "notes-session", &row.project);
                    let name = "Imported workspace notes";
                    insert_session(tx, project, &session, name)?;
                    track(tx, run, "session", &session, &session, Some(&hash(name)))?;
                    first_sessions.insert(project, session);
                    first_sessions.get(project.as_str()).ok_or_else(integrity)?
                }
            },
        };
        let note: i64 = tx
            .query_row(
                "INSERT INTO knowledge_notes(request_id,project,session,title,body)
             VALUES (?1,?2,?3,?4,?5) RETURNING id",
                params![
                    id(run, "note", &row.source_key),
                    project,
                    session,
                    row.title,
                    row.body
                ],
                |row| row.get(0),
            )
            .map_err(sql_error)?;
        track(tx, run, "note", &row.source_key, &note.to_string(), None)?;
    }

    for row in captured.providers {
        let provider = id(run, "provider", &row.id);
        tx.execute(
            "INSERT INTO desktop_provider_profiles
             (id,adapter_id,display_name,endpoint,auth_mode,api_key_origin,api_key_env,default_model)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
            params![provider, row.adapter_id, row.name, row.endpoint, row.auth_mode,
                row.api_key_origin, row.api_key_env, row.default_model],
        )
        .map_err(sql_error)?;
        track(tx, run, "provider", &row.source_key, &provider, None)?;
    }

    tx.execute_batch(publication::SCHEMA).map_err(sql_error)?;
    for row in captured.artifacts {
        let project = projects.get(&row.project).ok_or_else(integrity)?;
        if row
            .session
            .is_some_and(|session| !sessions.contains_key(&session))
            || hash(&row.bytes) != row.sha256
        {
            return Err(integrity());
        }
        let edition = publication::Publication {
            name: &row.name,
            media_type: &row.content_type,
            bytes: &row.bytes,
        };
        publication::validate(&edition)?;
        let receipt = publication::insert_publication(
            tx,
            project,
            edition.name,
            edition.media_type,
            (None, None),
            edition.bytes,
        )?;
        track(
            tx,
            run,
            "edition",
            &row.source_key,
            &json!([project, receipt.name, receipt.version]).to_string(),
            Some(&row.sha256),
        )?;
    }

    for row in captured.schedules {
        let project = projects.get(&row.project).ok_or_else(integrity)?;
        let schedule = id(run, "reminder", &row.source_key);
        tx.execute(
            "INSERT INTO native_reminder_schedules(id,project,message,interval_seconds,next_due_at,enabled)
             VALUES (?1,?2,?3,?4,?5,0)",
            params![schedule, project, row.message, row.interval_seconds, row.next_due_at],
        )
        .map_err(sql_error)?;
        track(tx, run, "reminder", &row.source_key, &schedule, None)?;
    }

    for (index, entry) in captured.plan.reauth_required.into_iter().enumerate() {
        let key = json!([index, entry.provider_id, entry.profile_name, entry.reason]).to_string();
        let row_id = id(run, "reauth", &key);
        tx.execute(
            "INSERT INTO migration_reauth_items(id,migration_id,provider_id,profile_name,reason)
             VALUES(?1,?2,?3,?4,?5)",
            params![
                row_id,
                run,
                entry.provider_id,
                entry.profile_name,
                entry.reason
            ],
        )
        .map_err(sql_error)?;
        track(tx, run, "reauth", &key, &row_id, None)?;
    }

    for entry in captured.plan.reapproval_required {
        let key = json!([entry.item_kind, entry.item_key]).to_string();
        let row_id = id(run, "reapproval", &key);
        tx.execute(
            "INSERT INTO migration_reapproval_items(id,migration_id,item_kind,item_key,label)
             VALUES(?1,?2,?3,?4,?5)",
            params![row_id, run, entry.item_kind, entry.item_key, entry.label],
        )
        .map_err(sql_error)?;
        if !matches!(
            entry.item_kind.as_str(),
            "permission_grant" | "schedule" | "reminder"
        ) {
            tx.execute(
                "INSERT INTO migration_quarantined_extensions(id) VALUES(?1)",
                [&row_id],
            )
            .map_err(sql_error)?;
        }
        track(tx, run, "reapproval", &key, &row_id, None)?;
    }

    for row in captured.archives {
        tx.execute(
            "INSERT INTO migration_legacy_archive(migration_id,category,source_id,reason,redacted_body,source_sha256)
             VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(source_id,source_sha256) DO NOTHING",
            params![run, row.category, row.source_id, row.reason, row.redacted_body, row.source_sha256],
        )
        .map_err(sql_error)?;
        let archive_id: i64 = tx
            .query_row(
                "SELECT seq FROM migration_legacy_archive WHERE source_id=?1 AND source_sha256=?2",
                params![row.source_id, row.source_sha256],
                |row| row.get(0),
            )
            .map_err(sql_error)?;
        track(
            tx,
            run,
            "archive",
            &row.source_key,
            &archive_id.to_string(),
            Some(&row.source_sha256),
        )?;
    }
    Ok(())
}

fn insert_bot(
    tx: &Transaction<'_>,
    project: &str,
    bot: &str,
    name: &str,
    role: &str,
    instructions: &str,
    enabled: bool,
) -> Result<()> {
    tx.execute(
        "INSERT INTO bots(project,id) VALUES(?1,?2)",
        params![project, bot],
    )
    .map_err(sql_error)?;
    tx.execute(
        "INSERT INTO bot_profiles(project,bot,revision,name,role,instructions,enabled)
         VALUES(?1,?2,1,?3,?4,?5,?6)",
        params![project, bot, name, role, instructions, enabled],
    )
    .map_err(sql_error)?;
    Ok(())
}

pub(super) fn verify_editions(db: &Connection, run: &str) -> Result<()> {
    let editions = rows(
        db,
        "SELECT native_ref,sha256 FROM migration_items WHERE migration_id=?1 AND category='edition'",
        [run],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
    )?;
    for (reference, expected) in editions {
        let pin: (String, String, i64) = serde_json::from_str(&reference).map_err(decode_error)?;
        let (digest, bytes): (String, Option<Vec<u8>>) = db
            .query_row(
                "SELECT digest,CASE WHEN length(bytes)<=?4 THEN bytes END FROM native_publications
             WHERE project=?1 AND name=?2 AND version=?3",
                params![
                    pin.0,
                    pin.1,
                    pin.2,
                    publication::MAX_PUBLICATION_BYTES as i64
                ],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(sql_error)?
            .ok_or_else(integrity)?;
        if digest != expected || !bytes.is_some_and(|bytes| hash(bytes) == expected) {
            return Err(integrity());
        }
    }
    Ok(())
}

pub(super) fn undo(tx: &Transaction<'_>, run: &str) -> Result<()> {
    let refs = rows(
        tx,
        "SELECT category,native_ref,sha256 FROM migration_items WHERE migration_id=?1
         ORDER BY CASE category WHEN 'project' THEN 5 WHEN 'roster' THEN 4
         WHEN 'session' THEN 3 WHEN 'branch' THEN 3 WHEN 'bot' THEN 2 ELSE 1 END, source_key",
        [run],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        },
    )?;
    tx.execute(
        "UPDATE desktop_projects SET active_session=NULL
         WHERE id IN (SELECT native_ref FROM migration_items WHERE migration_id=?1 AND category='project')",
        [run],
    ).map_err(sql_error)?;
    tx.execute(
        "UPDATE desktop_selection SET project=(SELECT id FROM desktop_projects
           WHERE id NOT IN (SELECT native_ref FROM migration_items WHERE migration_id=?1 AND category='project')
           ORDER BY seq LIMIT 1)
         WHERE project IN (SELECT native_ref FROM migration_items WHERE migration_id=?1 AND category='project')",
        [run],
    ).map_err(sql_error)?;

    for (kind, reference, expected) in refs {
        match kind.as_str() {
            "archive" => undo_archive(tx, run, &reference)?,
            "reapproval" => delete(tx, "DELETE FROM migration_reapproval_items WHERE id=?1 AND migration_id=?2 AND status='disabled_pending_approval'", params![reference, run])?,
            "reauth" => delete(tx, "DELETE FROM migration_reauth_items WHERE id=?1 AND migration_id=?2 AND resolved=0", params![reference, run])?,
            "reminder" => delete(tx, "DELETE FROM native_reminder_schedules WHERE id=?1 AND enabled=0", [&reference])?,
            "edition" => {
                let (project,name,version): (String,String,i64) = serde_json::from_str(&reference).map_err(decode_error)?;
                delete(tx, "DELETE FROM native_publications WHERE project=?1 AND name=?2 AND version=?3 AND digest=?4",
                   params![project, name, version, expected])?;
            }
            "provider" => delete(tx,
                "DELETE FROM desktop_provider_profiles WHERE id=?1 AND revision=1 AND is_active=0 AND credential_file IS NULL",
                [&reference])?,
            "note" => delete(tx, "DELETE FROM knowledge_notes WHERE id=?1 AND revision=1 AND pinned=0", [&reference])?,
            "bot-memory" => {
                let (project, bot): (String,String) = serde_json::from_str(&reference).map_err(decode_error)?;
                check_hash(tx, "SELECT body FROM bot_memory WHERE project=?1 AND bot=?2", params![project,bot], expected.as_deref())?;
                delete(tx, "DELETE FROM bot_memory WHERE project=?1 AND bot=?2", params![project,bot])?;
            }
            "bot" => {
                let (project, bot): (String,String) = serde_json::from_str(&reference).map_err(decode_error)?;
                delete(tx, "DELETE FROM bot_profiles WHERE project=?1 AND bot=?2 AND revision=1", params![project,bot])?;
                delete(tx, "DELETE FROM bots WHERE project=?1 AND id=?2", params![project,bot])?;
            }
            "roster" => delete(tx, "DELETE FROM bot_roster_initialized WHERE project=?1", [&reference])?,
            "branch" | "session" => {
                if kind == "branch" {
                    tx.execute("DELETE FROM pi_archive_entries WHERE session=?1", [&reference]).map_err(sql_error)?;
                    delete(tx, "DELETE FROM pi_archive_branches WHERE session=?1 AND source_sha256=?2",
                        params![reference, expected])?;
                } else {
                    check_hash(tx, "SELECT name FROM desktop_sessions WHERE session=?1", [&reference], expected.as_deref())?;
                }
                delete(tx, "DELETE FROM desktop_sessions WHERE session=?1", [&reference])?;
                delete(tx, "DELETE FROM sessions WHERE session=?1", [&reference])?;
            }
            "project" => {
                check_hash(tx, "SELECT name FROM desktop_projects WHERE id=?1", [&reference], expected.as_deref())?;
                delete(tx, "DELETE FROM desktop_projects WHERE id=?1 AND model IS NULL", [&reference])?;
            }
            _ => return Err(integrity()),
        }
    }
    tx.execute("DELETE FROM migration_items WHERE migration_id=?1", [run])
        .map_err(sql_error)?;
    Ok(())
}

fn check_hash(
    tx: &Transaction<'_>,
    sql: &str,
    args: impl rusqlite::Params,
    expected: Option<&str>,
) -> Result<()> {
    let current: String = tx
        .query_row(sql, args, |row| row.get(0))
        .map_err(|_| in_use())?;
    if Some(hash(current).as_str()) != expected {
        return Err(in_use());
    }
    Ok(())
}

fn delete(tx: &Transaction<'_>, sql: &str, args: impl rusqlite::Params) -> Result<()> {
    if tx.execute(sql, args).map_err(|_| in_use())? != 1 {
        return Err(in_use());
    }
    Ok(())
}

fn undo_archive(tx: &Transaction<'_>, run: &str, reference: &str) -> Result<()> {
    let next_owner: Option<String> = tx
        .query_row(
            "SELECT migration_id FROM migration_items
         WHERE category='archive' AND native_ref=?1 AND migration_id<>?2
         ORDER BY migration_id LIMIT 1",
            params![reference, run],
            |row| row.get(0),
        )
        .optional()
        .map_err(sql_error)?;
    if let Some(owner) = next_owner {
        tx.execute(
            "UPDATE migration_legacy_archive SET migration_id=?3 WHERE seq=?1 AND migration_id=?2",
            params![reference, run, owner],
        )
        .map_err(sql_error)?;
    } else {
        delete(
            tx,
            "DELETE FROM migration_legacy_archive WHERE seq=?1",
            [reference],
        )?;
    }
    Ok(())
}
