//! SQLite stores durable projections. Only committed revisions wake subscribers.
//! Reconnecting clients can request a fresh snapshot even after a process restart.
use crate::{files::Roots, flag, git::Repo, id, now, required};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::{Value, json};
use std::{fs::File, path::Path, sync::Mutex};
use tokio::sync::watch;

mod bootstrap;
mod composer;
mod favorites;
mod fork;
mod history;
mod import;
mod projection;
mod queries;
mod queue;
pub(crate) mod records;
mod turns;
pub(crate) mod visits;
pub(crate) use projection::Projection;

pub struct Database {
    conn: Mutex<Connection>,
    _owner: File,
    pub environment: String,
    pub initial: Value,
    pub(crate) deferred_archive: Option<Value>,
    pub changes: watch::Sender<i64>,
    pub record_changes: watch::Sender<i64>,
    pub config_changes: watch::Sender<i64>,
}

pub(crate) fn read_meta(db: &Connection, key: &str) -> Result<Option<String>> {
    Ok(db
        .query_row("SELECT value FROM meta WHERE name=?", [key], |r| r.get(0))
        .optional()?)
}

fn put_meta(db: &Connection, key: &str, value: &str) -> Result<()> {
    db.execute(
        "INSERT OR REPLACE INTO meta(name,value) VALUES (?,?)",
        (key, value),
    )?;
    Ok(())
}

fn sequence(db: &Connection) -> Result<i64> {
    Ok(db.query_row("SELECT seq FROM revision", [], |row| row.get(0))?)
}

fn advance(db: &Connection) -> Result<i64> {
    Ok(
        db.query_row("UPDATE revision SET seq=seq+1 RETURNING seq", [], |row| {
            row.get(0)
        })?,
    )
}

pub(crate) fn project(db: &Connection, key: &str) -> Result<Value> {
    let raw: String = db
        .query_row(
            "SELECT data FROM projects WHERE id=? AND data->>'deletedAt' IS NULL",
            [key],
            |r| r.get(0),
        )
        .context("Unknown project")?;
    Ok(serde_json::from_str(&raw)?)
}

pub(crate) fn insert_project(
    db: &Connection,
    key: &str,
    path: &Path,
    name: Option<&str>,
) -> Result<Value> {
    let at = now();
    let title = name
        .or_else(|| path.file_name()?.to_str())
        .unwrap_or("Project");
    let value = json!({"id":key,"workspaceRoot":path,"title":title,"hasCustomTitle":name.is_some(),
        "defaultModelSelection":null,"defaultThreadEnvMode":null,"autoPull":false,"scripts":[],
        "trackedFolders":[],"createdAt":at,"updatedAt":at,"archivedAt":null,"deletedAt":null});
    db.execute(
        "INSERT INTO projects(id,data) VALUES(?,?)",
        (key, value.to_string()),
    )?;
    Ok(value)
}

impl Database {
    pub fn open(
        state: &Path,
        roots: &Roots,
        selection: &Value,
        import: Option<&Path>,
        restoring_window: bool,
    ) -> Result<Self> {
        let owner = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(state.join("host.lock"))?;
        owner
            .try_lock()
            .context("Another T3 Code host owns this profile")?;
        let mut db = Connection::open(state.join("t3-code.sqlite"))?;
        db.execute_batch("PRAGMA journal_mode=WAL;
            PRAGMA synchronous=FULL;
            PRAGMA foreign_keys=ON;
            CREATE TABLE IF NOT EXISTS meta(name TEXT PRIMARY KEY,value TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS records(namespace TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL CHECK(json_valid(value)),
                updated TEXT NOT NULL,PRIMARY KEY(namespace,key));
            CREATE TABLE IF NOT EXISTS revision(seq INTEGER NOT NULL);
            INSERT INTO revision SELECT 0 WHERE NOT EXISTS (SELECT 1 FROM revision);
            CREATE TABLE IF NOT EXISTS projects(id TEXT PRIMARY KEY,data TEXT NOT NULL CHECK(json_valid(data)));
            CREATE UNIQUE INDEX IF NOT EXISTS active_root ON projects(json_extract(data,'$.workspaceRoot'))
                WHERE json_extract(data,'$.deletedAt') IS NULL;
            CREATE TABLE IF NOT EXISTS threads(id TEXT PRIMARY KEY,project TEXT NOT NULL REFERENCES projects(id),
                data TEXT NOT NULL CHECK(json_valid(data)),summary TEXT NOT NULL CHECK(json_valid(summary)));
            CREATE INDEX IF NOT EXISTS thread_project ON threads(project);
            CREATE INDEX IF NOT EXISTS guest_link ON threads(summary->>'$.guestShare.id') WHERE summary->>'$.guestShare.id' IS NOT NULL;
            CREATE TABLE IF NOT EXISTS receipts(id TEXT PRIMARY KEY,hash TEXT NOT NULL,result TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS outbox(run TEXT PRIMARY KEY,thread TEXT NOT NULL REFERENCES threads(id),
                started INTEGER NOT NULL DEFAULT 0,body TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS attachments(id TEXT PRIMARY KEY,metadata TEXT NOT NULL,created INTEGER NOT NULL);
            CREATE TABLE IF NOT EXISTS native_sessions(thread TEXT NOT NULL,provider TEXT NOT NULL,session TEXT NOT NULL,
                PRIMARY KEY(thread,provider));")?;
        let tx = db.transaction()?;
        let environment = read_meta(&tx, "environment")?.unwrap_or_else(id);
        put_meta(&tx, "environment", &environment)?;
        let cwd = roots
            .project
            .to_str()
            .context("Expected a UTF-8 project path")?;
        if let Some(file) = import {
            import::history(&tx, file, cwd)?;
        }
        let existing:Option<String>=tx.query_row("SELECT id FROM projects WHERE data->>'workspaceRoot'=? AND data->>'deletedAt' IS NULL",
            [cwd],|row|row.get(0)).optional()?;
        let created = existing.is_none();
        let project_id = existing.unwrap_or_else(id);
        let p = if created {
            insert_project(&tx, &project_id, &roots.project, None)?
        } else {
            project(&tx, &project_id)?
        };
        let deferred_archive =
            (restoring_window && !p["archivedAt"].is_null()).then(|| p["archivedAt"].clone());
        let mut initial = json!({"cwd":cwd,"projectName":p["title"],"bootstrapProjectId":project_id,
            "bootstrapProjectCreated":created});
        let mut changed = created;
        // Keep the remembered folder without entering or creating a conversation
        // inside an archived project. Do not switch to another project or account.
        if deferred_archive.is_none() {
            let thread:Option<String>=tx.query_row("SELECT id FROM threads WHERE project=? AND summary->>'deletedAt' IS NULL
                AND summary->>'archivedAt' IS NULL AND coalesce(summary->'lineage'->>'workflowStep',0)=0 ORDER BY summary->>'updatedAt' DESC LIMIT 1",[&project_id],|row|row.get(0)).optional()?;
            if let Some(thread_id) = thread {
                initial["bootstrapThreadId"] = json!(thread_id);
                initial["bootstrapThreadCreated"] = json!(false);
            } else if let Some(selection) =
                bootstrap::model(&Self::settings_from(&tx)?, &p, selection)
            {
                let thread_id = id();
                let projection = Projection::new(
                    &thread_id,
                    &project_id,
                    &json!({
                        "title":"New thread","createdBy":"system","creationSource":"server","modelSelection":selection,
                        "runtimeMode":"approval-required","interactionMode":"default","branch":Repo::new(&roots.project).head()
                    }),
                )?;
                projection.insert(&tx)?;
                initial["bootstrapThreadId"] = json!(thread_id);
                initial["bootstrapThreadCreated"] = json!(true);
                changed = true;
            }
        }
        // A disabled default can leave a newly registered project without
        // a bootstrap thread. Publish the project, not a substitute account.
        if changed {
            advance(&tx)?;
        }
        let seq = sequence(&tx)?;
        tx.commit()?;
        Ok(Self {
            conn: Mutex::new(db),
            _owner: owner,
            environment,
            initial,
            deferred_archive,
            changes: watch::channel(seq).0,
            record_changes: watch::channel(0).0,
            config_changes: watch::channel(0).0,
        })
    }

    pub fn read<T>(&self, work: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let db = self
            .conn
            .lock()
            .map_err(|_| anyhow::anyhow!("Database unavailable"))?;
        work(&db)
    }

    pub fn transaction<T>(
        &self,
        work: impl FnOnce(&Transaction<'_>, i64) -> Result<T>,
    ) -> Result<T> {
        let mut db = self
            .conn
            .lock()
            .map_err(|_| anyhow::anyhow!("Database unavailable"))?;
        let tx = db.transaction()?;
        let revision = advance(&tx)?;
        let result = work(&tx, revision)?;
        tx.commit()?;
        self.changes.send_replace(revision);
        Ok(result)
    }

    /// Receipt, projection and any scheduled effects share one commit. Retry
    /// after a lost response cannot enqueue a second provider turn.
    pub fn command(
        &self,
        method: &str,
        input: &Value,
        work: impl FnOnce(&Transaction<'_>, i64) -> Result<Value>,
    ) -> Result<Value> {
        let command = required(input, "commandId")?;
        let hash = crate::digest(serde_json::to_vec(&(method, input))?);
        let mut db = self
            .conn
            .lock()
            .map_err(|_| anyhow::anyhow!("Database unavailable"))?;
        let tx = db.transaction()?;
        if let Some((old, result)) = tx
            .query_row(
                "SELECT hash,result FROM receipts WHERE id=?",
                [command],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?
        {
            ensure!(
                old == hash,
                "Command ID was already used with different arguments"
            );
            return Ok(serde_json::from_str(&result)?);
        }
        let revision = advance(&tx)?;
        let result = work(&tx, revision)?;
        tx.execute(
            "INSERT INTO receipts(id,hash,result) VALUES(?,?,?)",
            params![command, hash, result.to_string()],
        )?;
        tx.commit()?;
        self.changes.send_replace(revision);
        Ok(result)
    }

    pub fn settings(&self) -> Result<Value> {
        self.read(Self::settings_from)
    }
    pub(crate) fn settings_from(db: &Connection) -> Result<Value> {
        let mut settings = Self::raw_settings(db)?;
        Self::effective_settings(&mut settings)?;
        Ok(settings)
    }

    fn raw_settings(db: &Connection) -> Result<Value> {
        Ok(serde_json::from_str(
            &read_meta(db, "settings")?.unwrap_or_else(|| "{}".to_owned()),
        )?)
    }
    fn effective_settings(data: &mut Value) -> Result<()> {
        crate::policy::apply(data)?;
        data.as_object_mut()
            .context("Invalid settings")?
            .entry("defaultRuntimeMode")
            .or_insert_with(|| json!("approval-required"));
        Ok(())
    }

    pub fn update_settings(
        &self,
        host: &crate::Host,
        patch: &Value,
        caller_project: Option<&str>,
    ) -> Result<Value> {
        let input = patch;
        let patch = patch.as_object().context("Missing settings patch")?;
        let (before, settings) = self.edit_records(|db| {
            let mut current = Self::raw_settings(db)?;
            let mut original = current.clone();
            favorites::apply(&mut current, input, caller_project)?;
            for (key, value) in patch {
                if favorites::handles(key) {
                    continue;
                }
                ensure!(
                    !matches!(
                        key.as_str(),
                        "cloudSpeechCredentials" | "worktreesDirectory"
                    ),
                    "Configure provider and storage paths at host startup"
                );
                if key == "observability" {
                    for (field, text) in value
                        .as_object()
                        .context("Invalid observability settings")?
                    {
                        ensure!(
                            matches!(
                                field.as_str(),
                                "otlpTracesUrl" | "otlpMetricsUrl" | "otlpLogsUrl"
                            ) && text.is_string(),
                            "Invalid observability field"
                        );
                        current[key][field] = text.clone();
                    }
                } else if matches!(
                    key.as_str(),
                    "mcpServers"
                        | "projectSettingsOverrides"
                        | "secretProviders"
                        | "textGenerators"
                        | "usageLimitSources"
                ) {
                    crate::mcp::settings::merge(&mut current[key], value)?;
                } else {
                    current[key] = value.clone();
                }
            }
            // Vet the user's actual patch and restore every echoed overlay
            // before touching credentials, listeners or durable settings.
            crate::policy::changes(&original, &mut current, input)?;
            if ["deviceHosts", "easDeviceHosts", "simlockDeviceHosts"]
                .iter()
                .any(|key| patch.contains_key(*key))
            {
                crate::device::protect(host, db, &original, &mut current)?;
            }
            if patch.contains_key("observability") && crate::policy::allowed("telemetry") {
                crate::diagnostics::telemetry::protect(host, db, &mut current, &original)?;
            }
            if patch.contains_key("usageLimitSources") {
                crate::setup::operations::protect(host, db, &original, &mut current)?;
            }
            if patch.contains_key("textGenerators") || patch.contains_key("providerInstances") {
                crate::generation::api::protect(host, db, &original, &mut current)?;
            }
            if patch.contains_key("secretProviders") {
                crate::secrets::source::validate(&current["secretProviders"])?;
            }
            if patch.contains_key("mcpServers")
                || patch.contains_key("projectSettingsOverrides")
                || patch.contains_key("disabledSkills")
            {
                crate::mcp::settings::protect(host, db, &original, &mut current, caller_project)?;
            }
            ensure!(
                current.to_string().len() <= 4 * 1024 * 1024,
                "Settings too large"
            );
            put_meta(db, "settings", &current.to_string())?;
            Self::effective_settings(&mut original)?;
            Self::effective_settings(&mut current)?;
            Ok((original, current))
        })?;
        if settings
            .get("enablePreviewTunnel")
            .is_some_and(|v| v != true)
        {
            host.preview.close_tunnels();
        }
        host.devices.reconfigure(&before, &settings);
        if before["promptSuggestionsEnabled"] == true
            && settings["promptSuggestionsEnabled"] != true
        {
            host.suggestions.clear();
        }
        self.config_changes.send_modify(|v| *v += 1);
        Ok(settings)
    }

    /// A mobile repository group picks its first equally eligible checkout.
    /// Match ProjectStore.listShells without reordering internal or MCP pages.
    pub(crate) fn app_shell(&self, archived: bool) -> Result<Value> {
        fn key(project: &Value) -> (Option<&str>, Option<&str>) {
            (project["createdAt"].as_str(), project["id"].as_str())
        }
        let mut snapshot = self.shell(archived)?;
        snapshot["projects"]
            .as_array_mut()
            .context("Expected a shell project list")?
            .sort_by(|a, b| key(a).cmp(&key(b)));
        Ok(snapshot)
    }

    pub fn shell(&self, archived: bool) -> Result<Value> {
        self.read(|db|{
            let rows=|sql:&str|->Result<Vec<Value>>{
                let mut stmt=db.prepare(sql)?;
                let iter=stmt.query_map([],|r|r.get::<_,String>(0))?;
                iter.map(|r| Ok(serde_json::from_str(&r?)?)).collect()
            };
            let projects=rows("SELECT data FROM projects WHERE data->>'deletedAt' IS NULL ORDER BY rowid")?;
            let mut threads=rows("SELECT summary FROM threads JOIN projects ON threads.project=projects.id
                WHERE projects.data->>'deletedAt' IS NULL AND summary->>'deletedAt' IS NULL ORDER BY summary->>'updatedAt' DESC")?;
            let (archived_rows,live):(Vec<_>,Vec<_>)=threads.drain(..).partition(|t|!t["archivedAt"].is_null());
            Ok(json!({"schemaVersion":2,"snapshotSequence":sequence(db)?,
                "threads":if archived{archived_rows}else{live},"archivedThreads":[],"projects":projects}))
        })
    }

    pub fn detail(&self, thread: &str) -> Result<Value> {
        self.read(|db|{
            let projection=Projection::load(db,thread)?;
            Ok(json!({"kind":"snapshot","snapshotSequence":sequence(db)?,"projection":projection.0}))
        })
    }

    pub fn project_command(&self, roots: &Roots, input: &Value) -> Result<Value> {
        let name = required(input, "type")?;
        let key = required(input, "projectId")?;
        let new_path = input["workspaceRoot"]
            .as_str()
            .map(|p| -> Result<_> {
                let path = Path::new(p);
                if name == "project.create"
                    && flag(input, "createWorkspaceRootIfMissing")
                    && !path.try_exists()?
                {
                    let parent = roots.resolve(path.parent().context("No project parent")?)?;
                    let dir = parent.join(path.file_name().context("Invalid project folder name")?);
                    std::fs::create_dir(&dir)?;
                    return roots.resolve(&dir);
                }
                roots.resolve(path)
            })
            .transpose()?;
        if let Some(path) = &new_path {
            ensure!(path.is_dir(), "Invalid project root");
        }
        self.command("projects.mutate",input,|db,_|{
            let mut p=match name{
                "project.create"=>insert_project(db,key,new_path.as_deref().context("Missing workspace")?,Some(required(input,"title")?))?,
                "project.update"=>project(db,key)?,
                "project.delete"=>{
                    ensure!(!crate::forge::clones::running(db,key)?,"Cancel the running clone first");
                    for group in ["project-clones","clone-options"]{records::delete(db,group,key)?;}
                    let mut p=project(db,key)?;
                    let count:i64=db.query_row("SELECT count(*) FROM threads WHERE project=? AND summary->>'deletedAt' IS NULL",[key],|r|r.get(0))?;
                    ensure!(count==0 || flag(input,"force"), "Project contains threads");
                    let running:i64=db.query_row("SELECT count(*) FROM outbox JOIN threads ON outbox.thread=threads.id WHERE project=?",[key],|r|r.get(0))?;
                    ensure!(running==0,"Stop running threads before removing the project");
                    p["deletedAt"]=json!(now());
                    p
                }
                _=>bail!("Unknown project command"),
            };
            if let Some(path)=new_path {
                if p["workspaceRoot"]!=json!(path){
                    let busy:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM outbox JOIN threads ON threads.id=outbox.thread WHERE project=?)",[key],|r|r.get(0))?;
                    ensure!(!busy,"Stop active turns before changing the project directory");
                    db.execute("DELETE FROM native_sessions WHERE thread IN (SELECT id FROM threads WHERE project=?)",[key])?;
                }
                p["workspaceRoot"]=json!(path);
            }
            if input.get("trackedFolders").is_some()||input.get("trackFolders").is_some()||input.get("untrackFolders").is_some(){
                let mut folders=if input.get("trackedFolders").is_some(){Vec::new()}
                    else{p["trackedFolders"].as_array().cloned().unwrap_or_default()};
                if let Some(remove)=input["untrackFolders"].as_array(){folders.retain(|row|!remove.contains(&row["path"]));}
                for item in ["trackedFolders","trackFolders"].iter().flat_map(|field|input[*field].as_array().into_iter().flatten()){
                    let path=Path::new(required(item,"path")?);
                    ensure!(path.is_absolute(),"Tracked folders must be absolute");
                    let dir=roots.resolve(path)?;
                    let title=required(item,"name")?.trim();
                    ensure!(dir.is_dir() && p["workspaceRoot"]!=json!(dir) && title.chars().count()<=128,"Invalid tracked folder");
                    let path=json!(dir);
                    folders.retain(|row|row["path"]!=path);
                    folders.push(json!({"path":path,"name":title}));
                }
                ensure!(folders.len()<=128,"Too many tracked folders");
                p["trackedFolders"]=Value::Array(folders);
            }
            if input.get("title").is_some(){required(input,"title")?;}
            if let Some(scripts)=input.get("scripts"){
                let scripts=scripts.as_array().context("Invalid project scripts")?;
                let mut ids=std::collections::HashSet::new();
                for script in scripts{
                    ensure!(ids.insert(required(script,"id")?),"Duplicate script");
                    required(script,"name")?;
                    ensure!(required(script,"command")?.len()<=65530,"Project command is too long");
                }
            }
            for field in ["title","defaultModelSelection","autoPull","projectIcon","faviconPath","defaultThreadEnvMode","scripts"]{
                if let Some(v)=input.get(field){p[field]=v.clone();}
            }
            // A new command may repeat a mark. Only its first transition records the time.
            let updated_at = now();
            for (key, at) in [("pinned", "pinnedAt"), ("archived", "archivedAt")] {
                match input[key].as_bool() {
                    Some(true) if p[at].is_null() => p[at] = json!(updated_at),
                    Some(false) => p[at] = Value::Null,
                    _ => {}
                }
            }
            if input["title"].is_string(){p["hasCustomTitle"]=json!(true);}
            p["updatedAt"] = Value::String(updated_at);
            db.execute("UPDATE projects SET data=? WHERE id=?",(p.to_string(),key))?;
            Ok(p)
        })
    }

    pub fn ensure_project(&self, path: &Path, name: Option<&str>) -> Result<Value> {
        self.transaction(|db,_|{
            let path_text=path.to_str().context("Non UTF-8 workspace")?;
            let existing=db.query_row("SELECT id FROM projects WHERE data->>'workspaceRoot'=? AND data->>'deletedAt' IS NULL",
                [path_text],|r|r.get::<_,String>(0)).optional()?;
            let key=existing.unwrap_or_else(id);
            if project(db,&key).is_err(){insert_project(db,&key,path,name)?;}
            Ok(json!({"projectId":key,"workspaceRoot":path}))
        })
    }
}

#[cfg(test)]
mod favorite_tests;

#[cfg(test)]
mod bootstrap_tests;

#[cfg(test)]
mod search_tests;

#[cfg(test)]
mod older_settled_tests;
