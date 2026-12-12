//! Project folders, scratch threads and repository discovery. Directory grants
//! originate in the host. A workspace file cannot grant access to a sibling.
use crate::{
    Host,
    db::{self, Projection, records},
    flag,
    git::Repo,
    id, now, required,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

mod task_folder;

fn read_config(path: &Path) -> Result<Value> {
    if !path.try_exists()? {
        return Ok(Value::Null);
    }
    let stat = fs::symlink_metadata(path)?;
    ensure!(
        stat.is_file() && stat.len() <= 1024 * 1024,
        "Invalid project configuration file"
    );
    let raw = fs::read_to_string(path)?;
    json5::from_str(raw.trim_start_matches('\u{feff}'))
        .map_err(|_| anyhow::anyhow!("Invalid JSON in {}", path.display()))
}

fn label(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .chars()
        .take(128)
        .collect()
}

fn repository(path: &Path) -> bool {
    path.join(".git").exists() && Repo::new(path).root().as_deref() == Some(path)
}

fn children(path: &Path) -> Result<Vec<PathBuf>> {
    let mut paths = vec![];
    for entry in fs::read_dir(path)?.flatten().take(20000) {
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.')
            || matches!(
                name.to_str(),
                Some("node_modules" | "target" | "dist" | "build" | "__pycache__" | "vendor")
            )
        {
            continue;
        }
        paths.push(entry.path());
    }
    paths.sort();
    Ok(paths)
}

impl Host {
    pub(crate) fn project(&self, pid: &str) -> Result<Value> {
        self.database.read(|db| db::project(db, pid))
    }

    fn folder(&self, path: &Path) -> Result<PathBuf> {
        let path = self.roots.resolve(path)?;
        ensure!(path.is_dir(), "The destination is not a folder");
        Ok(path)
    }

    pub(crate) fn project_root(&self, project: &Value) -> Result<PathBuf> {
        self.folder(Path::new(required(project, "workspaceRoot")?))
    }

    fn scan(&self, root: &Path) -> Result<Value> {
        let mut out = BTreeMap::new();
        let config = read_config(&root.join("t3.json"))?;
        let ignores: Vec<_> = config["ignoreRepositories"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|s| root.join(s))
            .collect();
        let ignored =
            |p: &Path| ignores.iter().any(|dir| p.starts_with(dir)) || p.starts_with(&self.state);
        let mut explore = children(root)?
            .into_iter()
            .map(|p| (p, 1))
            .collect::<Vec<_>>();
        while let Some((path, level)) = explore.pop() {
            if ignored(&path) {
                continue;
            }
            if repository(&path) {
                if path.join(".git").is_file()
                    && fs::read_to_string(path.join(".git"))
                        .is_ok_and(|s| s.contains("/worktrees/"))
                {
                    continue;
                }
                out.insert(path.clone(),json!({"name":label(&path),"path":path,"isGitRepository":true,"source":"child"}));
                if out.len() >= 128 {
                    break;
                }
            } else if level == 1
                && let Ok(next) = children(&path)
            {
                explore.extend(next.into_iter().map(|p| (p, 2)));
            }
        }
        let workspace = fs::read_dir(root)?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|ext| ext == "code-workspace") && !p.is_symlink())
            .min();
        if let Some(file) = &workspace {
            let content = read_config(file)?;
            for folder in content["folders"].as_array().into_iter().flatten() {
                let Some(path) = folder["path"].as_str() else {
                    continue;
                };
                let Ok(actual) = self.folder(&root.join(path)) else {
                    continue;
                };
                if actual == root || ignored(&actual) || out.len() >= 128 {
                    continue;
                }
                let name = folder["name"]
                    .as_str()
                    .filter(|n| !n.trim().is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| label(&actual));
                out.entry(actual.clone()).or_insert_with(||json!({"name":name,"path":actual,"isGitRepository":repository(&actual),"source":"code-workspace"}));
            }
        }
        Ok(
            json!({"workspaceRoot":root,"isGitRepository":repository(root),"codeWorkspaceFile":workspace,
            "folders":out.into_values().collect::<Vec<_>>()}),
        )
    }

    pub(crate) fn folders(&self, project: &Value) -> Result<Vec<Value>> {
        let root = self.project_root(project)?;
        let mut out = Vec::new();
        let mut seen = BTreeSet::new();
        let scan = self.scan(&root)?;
        for folder in project["trackedFolders"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|f| !flag(f, "discovered"))
            .chain(
                scan["folders"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|row| row["source"] == "child"),
            )
        {
            let path = required(folder, "path")?;
            if !seen.insert(path) || out.len() >= 128 {
                continue;
            }
            let actual = self.folder(Path::new(path)).ok();
            let state = match actual.as_deref() {
                None => "missing",
                Some(p) if repository(p) => "git",
                _ => "plain",
            };
            let mut item = json!({"name":folder["name"],"path":path,"state":state});
            if folder["source"] == "child" {
                item["discovered"] = json!(true);
            }
            if let Some(dir) = actual.filter(|_| state == "git") {
                item["hasCommits"] = json!(Repo::new(&dir).commit("HEAD").is_ok());
            }
            out.push(item);
        }
        Ok(out)
    }

    fn layout_commands(&self, project: &Value, input: &Value, approve: bool) -> Result<Value> {
        if !crate::policy::allowed("worktreeLayoutCommands") {
            if approve {
                crate::policy::require("worktreeLayoutCommands")?;
            }
            // Includes commands approved before the policy was installed.
            return Ok(json!({"commands":[]}));
        }
        let root = self.project_root(project)?;
        let key = required(project, "id")?;
        let config = read_config(&root.join("t3.json"))?;
        let mut saved = self
            .database
            .record("layout", key)?
            .unwrap_or_else(|| json!({}));
        if approve {
            for cmd in input["approvals"].as_array().context("Missing approvals")? {
                let kind = required(cmd, "kind")?;
                ensure!(
                    matches!(kind, "create" | "remove"),
                    "Invalid layout command"
                );
                ensure!(
                    cmd["command"].is_null()
                        || (cmd["command"].is_string()
                            && cmd["command"] == config["worktreeLayout"][kind]),
                    "Layout command has changed"
                );
                saved[kind] = cmd["command"].clone();
            }
            self.database.put("layout", key, &saved)?;
        }
        let mut out = Vec::new();
        for kind in ["create", "remove"] {
            if let Some(command) = config["worktreeLayout"][kind]
                .as_str()
                .filter(|s| !s.trim().is_empty())
            {
                out.push(json!({"kind":kind,"command":command,"approved":saved[kind]==command}));
            }
        }
        Ok(json!({"commands":out}))
    }

    fn move_thread(&self, input: &Value, promote: bool) -> Result<Value> {
        let thread = required(input, "threadId")?;
        let before = self.database.detail(thread)?["projection"]["thread"].clone();
        let source = required(&before, "projectId")?;
        let current = self.project(source)?;
        let target = &input["target"];
        let kind = if promote {
            "promote"
        } else {
            required(target, "type")?
        };
        let scratch = self.state.join("scratch");
        let mut override_dir = None;
        let mut root = None;
        let mut destination = source.to_owned();
        match kind {
            "promote" => {
                let path = self.folder(Path::new(required(&before, "worktreePath")?))?;
                ensure!(
                    path.parent() == Some(&scratch) && self.project_root(&current)? == scratch,
                    "Only a private scratch thread can become a project"
                );
                root = Some(path);
            }
            "project" => destination = required(target, "projectId")?.to_owned(),
            "scratch" => {
                let project = self.database.ensure_project(&scratch, Some("Scratch"))?;
                destination = required(&project, "projectId")?.to_owned();
            }
            "directory" | "project-directory" => {
                let path = Path::new(required(target, "path")?);
                ensure!(path.is_absolute(), "Choose an absolute path");
                let path = self.folder(path)?;
                if kind == "project-directory" {
                    ensure!(
                        before["worktreePath"].is_null()
                            && !Path::new(required(&current, "workspaceRoot")?).exists(),
                        "Project directory repair is only available for a missing root"
                    );
                    root = Some(path);
                } else {
                    override_dir = Some(path);
                }
            }
            _ => bail!("Unsupported workspace destination"),
        }
        self.database.transaction(|db,_|{
            let mut p=Projection::load(db,thread)?;
            // Another window may have archived the thread since the initial read.
            if kind == "project" {
                ensure!(p.0["thread"]["archivedAt"].is_null(), "Thread is unavailable.");
            }
            ensure!(p.0["thread"]["projectId"]==source&&p.0["thread"]["worktreePath"]==before["worktreePath"],"Workspace changed in another window");
            let mut ids=vec![thread.to_owned()];
            let mut project=db::project(db,&destination)?;
            if let Some(dir)=&root{
                let mut stmt=db.prepare("SELECT id FROM threads WHERE project=? AND summary->>'deletedAt' IS NULL AND summary->>'worktreePath' IS ?")?;
                let rows=stmt.query_map((source,before["worktreePath"].as_str()),|r|r.get(0))?;
                ids=rows.collect::<rusqlite::Result<Vec<String>>>()?;
                if promote{
                    destination=id();
                    project=db::insert_project(db,&destination,dir,before["title"].as_str())?;
                }else{
                    project["workspaceRoot"]=json!(dir);
                    project["updatedAt"]=json!(now());
                    db.execute("UPDATE projects SET data=? WHERE id=?",(project.to_string(),source))?;
                }
            }
            ensure!(project["archivedAt"].is_null(),"Project is archived");
            let project_root=self.project_root(&project)?;
            if override_dir.is_none()&&project_root==scratch {
                let existing=before["worktreePath"].as_str().map(PathBuf::from).filter(|path|path.parent()==Some(&scratch)&&path.is_dir()&&!path.is_symlink());
                override_dir=Some(existing.unwrap_or_else(||scratch.join(id())));
            }
            for key in &ids{
                let running:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM outbox WHERE thread=?)",[key],|r|r.get(0))?;
                ensure!(!running,"Stop pending and running turns before moving the workspace");
            }
            let cwd=override_dir.as_ref().unwrap_or(&project_root);
            if !cwd.exists()&&cwd.parent()==Some(&scratch){fs::create_dir(cwd)?;}
            let branch=Repo::new(cwd).head();
            for key in &ids{
                if key!=thread {p=Projection::load(db,key)?;}else if p.0["thread"]["id"]!=thread{p=Projection::load(db,thread)?;}
                let row=&mut p.0["thread"];
                row["projectId"]=json!(destination);
                row["worktreePath"]=json!(override_dir);
                row["activeProviderThreadId"]=Value::Null;
                row["branch"]=json!(branch);
                db.execute("DELETE FROM native_sessions WHERE thread=?",[key])?;
                db.execute("UPDATE threads SET project=? WHERE id=?",(&destination,key))?;
                p.save(db)?;
            }
            for mut task in records::list(db,"tasks")?{
                if ids.iter().any(|key|task["threadId"]==*key){
                    task["projectId"]=json!(destination);
                    records::put(db,"tasks",required(&task,"id")?,&task)?;
                }
            }
            if promote {Ok(json!({"projectId":destination}))}else{Ok(json!({"projectId":destination,"cwd":cwd}))}
        })
    }

    fn create_project(&self, input: &Value) -> Result<Value> {
        let name = required(input, "name")?.trim();
        ensure!(
            name.chars().count() <= 200
                && !name.contains(['/', '\\'])
                && name != "."
                && name != "..",
            "Invalid folder name"
        );
        let root = self.state.join("projects").join(name);
        fs::create_dir(&root)?;
        let repo = Repo::new(&root);
        let mut out = self.database.ensure_project(&root, Some(name))?;
        let init = repo
            .run(&["init", "-q"])
            .and_then(|_| repo.run(&["commit", "--allow-empty", "-q", "-m", "Initial commit"]));
        if let Err(error) = init {
            out["commitError"] = json!(error.to_string());
        }
        Ok(out)
    }

    pub(crate) fn workspace(&self, method: &str, input: &Value) -> Result<Value> {
        match method {
            "workspace.scanFolders" => {
                self.scan(&self.folder(Path::new(required(input, "workspaceRoot")?))?)
            }
            "workspace.listFolders" => {
                Ok(json!({"folders":self.folders(&self.project(required(input,"projectId")?)?)?}))
            }
            "workspace.layoutCommands" | "workspace.approveLayoutCommands" => self.layout_commands(
                &self.project(required(input, "projectId")?)?,
                input,
                method == "workspace.approveLayoutCommands",
            ),
            "workspace.taskFolder" => self.task_folder(input),
            "workspace.addTaskFolderRepository" => self.add_repository(input),
            "projects.createFromThread" => self.move_thread(input, true),
            "threads.moveWorkspace" => self.move_thread(input, false),
            "projects.ensureScratch" => self
                .database
                .ensure_project(&self.state.join("scratch"), Some("Scratch")),
            "projects.createNew" => self.create_project(input),
            _ => bail!("Unknown workspace operation"),
        }
    }
}
