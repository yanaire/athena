//! Local CLI transcript discovery and import. Scanning never starts an agent.
//! History is a sequence of run-less v2 messages, followed by a resumable
//! provider binding. The first local run freezes imported history.
use crate::{
    Host,
    config::providers,
    db::{self, Projection, records},
    digest, git, id, now, required, timestamp,
};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};
mod discover;
mod transcript;
use discover::{Catalog, File};
use transcript::{History, Message};

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("").trim()
}
fn as_time(t: SystemTime) -> String {
    timestamp(time::OffsetDateTime::from(t))
}
fn project_dirs(host: &Host) -> Result<BTreeMap<PathBuf, String>> {
    host.database.read(|db| {
        let mut q = db.prepare(
            "SELECT id,data->>'workspaceRoot' FROM projects WHERE data->>'deletedAt' IS NULL",
        )?;
        let rows = q.query_map([], |row| {
            Ok((
                PathBuf::from(row.get::<_, String>(1)?),
                row.get::<_, String>(0)?,
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    })
}
impl Host {
    pub(crate) fn sessions_api(&self, method: &str, input: &Value) -> Result<Value> {
        let cfg = self.database.settings()?;
        if method == "agentSessions.scan" {
            let found = Catalog::scan(&cfg)?;
            return found.candidates(self);
        }
        let project = required(input, "projectId")?;
        let existing = self.project(project).context("missing-project")?;
        let root = self.project_root(&existing)?;
        if let Some(expected) = input["expectedWorkspaceRoot"].as_str() {
            ensure!(
                Path::new(expected).canonicalize().ok().as_ref() == Some(&root),
                "changed-project"
            );
        }
        let catalog = Catalog::scan(&cfg)?;
        let mut count = 0;
        let mut skipped = 0;
        let mut budget = 4 * 1024 * 1024 * 1024u64;
        let mut seen = HashSet::new();
        for entry in catalog
            .files
            .iter()
            .filter(|v| {
                v.project == root
                    && v.modified.elapsed().unwrap_or_default() < Duration::from_secs(30 * 86400)
            })
            .take(100)
        {
            let path_id = digest(json!([entry.instance, entry.path]).to_string());
            if self.database.read(|db|{
                let Some(row)=records::read(db,"imported-transcript",&path_id)?else{return Ok(false)};
                let exists=db.query_row("SELECT EXISTS(SELECT 1 FROM threads WHERE id=? AND project=? AND summary->>'deletedAt' IS NULL)",
                    (s(&row,"thread"),project),|r|r.get::<_,bool>(0))?;
                Ok(exists&&row["fingerprint"]==entry.fingerprint)
            })?{skipped+=1;continue;}
            let Ok(history) = transcript::load(entry, &catalog, &mut budget) else {
                skipped += 1;
                continue;
            };
            if !seen.insert((entry.instance.clone(), history.native.clone())) {
                skipped += 1;
                continue;
            }
            let worktree =
                if entry.cwd != root && entry.worktree && self.roots.resolve(&entry.cwd).is_ok() {
                    Some(entry.cwd.as_path())
                } else {
                    None
                };
            if entry.worktree && worktree.is_none() {
                skipped += 1;
                continue;
            }
            let branch = worktree.and_then(|path| git::Repo::new(path).head());
            let updated = self.database.transaction(|db, _| {
                let current = db::project(db, project)?;
                ensure!(
                    current["workspaceRoot"] == existing["workspaceRoot"],
                    "changed-project"
                );
                let settings = providers::stored(db)?;
                ensure!(
                    providers::config(&settings, &entry.instance)
                        == providers::config(&cfg, &entry.instance),
                    "Provider profile changed"
                );
                let mode = settings["projectSettingsOverrides"][project]["defaultRuntimeMode"]
                    .as_str()
                    .or(settings["defaultRuntimeMode"].as_str())
                    .unwrap_or("approval-required");
                let mode = if providers::modes(&entry.driver).contains(&mode) {
                    mode
                } else {
                    "approval-required"
                };
                let info = Source {
                    project,
                    instance: &entry.instance,
                    driver: &entry.driver,
                    mode,
                    branch,
                    worktree,
                };
                let mut history = history;
                if let Some(name) = catalog
                    .names
                    .get(&(entry.instance.clone(), history.native.clone()))
                {
                    history.title = name.clone();
                }
                let (key, imported) = install(db, &info, &history)?;
                if let Some(key) = key {
                    records::put(
                        db,
                        "imported-transcript",
                        &path_id,
                        &json!({"thread":key,"fingerprint":entry.fingerprint}),
                    )?;
                }
                Ok(imported)
            })?;
            if updated {
                count += 1;
            } else {
                skipped += 1;
            }
        }
        Ok(json!({"importedCount":count,"skippedCount":skipped}))
    }
}
struct Source<'a> {
    project: &'a str,
    instance: &'a str,
    driver: &'a str,
    mode: &'a str,
    branch: Option<String>,
    worktree: Option<&'a Path>,
}
fn install(db: &Connection, source: &Source, history: &History) -> Result<(Option<String>, bool)> {
    let prior: Option<(String, String)> = db
        .query_row(
            "SELECT t.id,project FROM native_sessions n JOIN threads t ON n.thread=t.id
        WHERE n.provider=? AND n.session=? AND t.summary->>'deletedAt' IS NULL LIMIT 1",
            (source.instance, &history.native),
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let (thread, existing) = if let Some((id, project)) = prior {
        if project != source.project {
            return Ok((None, false));
        }
        let p = Projection::load(db, &id)?;
        if p.0["thread"]["historyOrigin"] != "v1_import" || !p.rows("runs").is_empty() {
            return Ok((Some(id), false));
        }
        (id, Some(p))
    } else {
        (id(), None)
    };
    let mut p = Projection::new(
        &thread,
        source.project,
        &json!({"title":history.title,"runtimeMode":source.mode,
        "interactionMode":"default","modelSelection":{"instanceId":source.instance,"model":history.model},
        "createdBy":"system","creationSource":"server","worktreePath":source.worktree,"branch":source.branch}),
    )?;
    let provider = format!(
        "provider:{}",
        digest(format!(
            "{}\0{}\0{}",
            thread, source.instance, history.native
        ))
    );
    let at = history
        .messages
        .first()
        .map(|m| m.at.as_str())
        .unwrap_or(&history.updated);
    let updated = &history.updated;
    let meta = &mut p.0["thread"];
    meta["historyOrigin"] = json!("v1_import");
    meta["activeProviderThreadId"] = json!(provider);
    meta["createdAt"] = json!(at);
    meta["updatedAt"] = json!(updated);
    meta["settledAt"] = json!(updated);
    meta["settledOverride"] = json!("settled");
    if let Some(old) = &existing {
        for k in [
            "title",
            "archivedAt",
            "lastVisitedAt",
            "pinnedAt",
            "pinOrderKey",
            "settledAt",
            "settledOverride",
            "snoozedAt",
            "snoozedUntil",
            "runtimeMode",
            "toolOverrides",
        ] {
            if let Some(value) = old.0["thread"].get(k) {
                meta[k] = value.clone();
            }
        }
    }
    p.0["updatedAt"] = json!(updated);
    p.add("providerThreads",json!({"id":provider,"driver":source.driver,"providerInstanceId":source.instance,
        "providerSessionId":null,"appThreadId":thread,"ownerNodeId":null,
        "nativeThreadRef":{"driver":source.driver,"nativeId":history.native,"strength":"strong"},
        "nativeConversationHeadRef":null,"status":"idle","firstRunOrdinal":null,"lastRunOrdinal":null,
        "handoffIds":[],"forkedFrom":null,"createdAt":at,"updatedAt":updated}));
    messages(&mut p, &thread, &history.messages, history.omitted);
    p.sync_visible();
    if existing.is_some() {
        db.execute(
            "UPDATE threads SET data=?,summary=? WHERE id=?",
            params![p.0.to_string(), p.summary().to_string(), thread],
        )?;
    } else {
        p.insert(db)?;
        db.execute(
            "INSERT INTO native_sessions(thread,provider,session) VALUES(?,?,?)",
            params![thread, source.instance, history.native],
        )?;
    }
    Ok((Some(thread), true))
}

fn messages(p: &mut Projection, thread: &str, items: &[Message], omitted: usize) {
    let base = |ordinal: usize, at: &str| {
        json!({"id":format!("import:{thread}:{ordinal:06}"),"threadId":thread,
        "runId":null,"nodeId":null,"providerThreadId":null,"providerTurnId":null,"nativeItemRef":null,"parentItemId":null,
        "ordinal":ordinal,"status":"completed","title":null,"startedAt":at,"completedAt":at,"updatedAt":at})
    };
    if omitted > 0
        && let Some(first) = items.first()
    {
        let mut notice = base(0, &first.at);
        notice["type"] = json!("system_notice");
        notice["message"] = json!(format!(
            "{omitted} earlier messages omitted. The original transcript is unchanged."
        ));
        p.add("turnItems", notice);
    }
    for (index, m) in items.iter().enumerate() {
        let id = format!("{thread}:{index:06}");
        let mut item = base(index + 1, &m.at);
        let user = m.user;
        p.add("messages",json!({"id":id,"threadId":thread,"runId":null,"nodeId":null,"role":if user{"user"}else{"assistant"},
            "text":m.text,"attachments":[],"createdBy":if user{"user"}else{"agent"},"creationSource":"server",
            "streaming":false,"createdAt":m.at,"updatedAt":m.at}));
        item["type"] = json!(if user {
            "user_message"
        } else {
            "assistant_message"
        });
        item["messageId"] = json!(id);
        item["text"] = json!(m.text);
        if user {
            item["inputIntent"] = json!("turn_start");
            item["createdBy"] = json!("user");
            item["creationSource"] = json!("server");
            item["attachments"] = json!([]);
        } else {
            item["streaming"] = json!(false);
        }
        p.add("turnItems", item);
    }
}

/// An immutable copy of ACP replay frames is installed with the same projection
/// transaction as the native binding. Importing twice never erases a local turn.
pub(crate) struct AcpImport<'a> {
    pub instance: &'a str,
    pub project: &'a str,
    pub profile: &'a Value,
    pub cwd: &'a Path,
    pub session: &'a Value,
    pub model: &'a str,
    pub history: Vec<(bool, String)>,
}

pub(crate) fn acp(host: &Host, source: AcpImport<'_>) -> Result<Value> {
    let AcpImport {
        instance,
        project,
        profile,
        cwd,
        session,
        model,
        history,
    } = source;
    let native = required(session, "sessionId")?;
    let title = s(session, "title");
    let updated = time::OffsetDateTime::parse(
        s(session, "updatedAt"),
        &time::format_description::well_known::Rfc3339,
    )
    .map(|v| timestamp(v.to_offset(time::UtcOffset::UTC)))
    .unwrap_or_else(|_| now());
    let omitted = history.len().saturating_sub(MAX_IMPORTED);
    let history = History {
        native: native.into(),
        model: model.into(),
        updated: updated.clone(),
        omitted,
        title: if title.is_empty() {
            "Imported ACP session".into()
        } else {
            title.chars().take(160).collect()
        },
        messages: history
            .into_iter()
            .skip(omitted)
            .map(|(user, text)| Message {
                user,
                text,
                at: updated.clone(),
            })
            .collect(),
    };
    host.database.transaction(|db,_|{
        let root=db::project(db,project)?;
        ensure!(host.project_root(&root)?==cwd,"Project changed during import");
        let settings=providers::stored(db)?;
        ensure!(providers::driver(&settings,instance)?=="acpRegistry"&&providers::runtime(&host.state,&settings,instance)==*profile,"Provider changed during import");
        let source=Source{instance,project,driver:"acpRegistry",mode:"approval-required",worktree:None,branch:None};
        let prior=db.query_row("SELECT t.id, t.project, json_array_length(t.data,'$.messages') FROM native_sessions n JOIN threads t ON t.id=n.thread
            WHERE n.provider=? AND n.session=? AND t.summary->>'deletedAt' IS NULL LIMIT 1",(instance,native),
            |r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,i64>(2)?))).optional()?;
        if let Some((id,owner,messages))=prior{
            ensure!(owner==project,"Session belongs to a different project");
            if messages>0||history.messages.is_empty(){return Ok(json!({"threadId":id,"imported":false}));}
        }
        let (thread,imported)=install(db,&source,&history)?;
        Ok(json!({"threadId":thread.context("Session is linked to another project")?,"imported":imported}))
    })
}
const MAX_IMPORTED: usize = 200;

pub(crate) fn populate_import(p: &mut Projection, thread: &str, history: &[Value]) -> Result<()> {
    ensure!(history.len() <= 2000, "At most 2,000 messages can be moved");
    let mut items = Vec::new();
    for msg in history {
        let at = required(msg, "createdAt")?;
        crate::schedule::clock::date(at)?;
        let role = required(msg, "role")?;
        let text = msg["text"].as_str().context("Missing message text")?;
        ensure!(
            matches!(role, "assistant" | "user") && text.chars().count() <= 200000,
            "Invalid imported message"
        );
        items.push(Message {
            user: role == "user",
            text: text.into(),
            at: at.into(),
        });
    }
    p.0["thread"]["historyOrigin"] = json!("v1_import");
    messages(p, thread, &items, 0);
    p.sync_visible();
    Ok(())
}
