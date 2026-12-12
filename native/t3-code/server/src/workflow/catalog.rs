//! Definition files are editable even when broken. The last complete,
//! validated set remains active until the replacement set loads successfully.
use super::*;
#[cfg(test)]
mod module_tests;
mod modules;
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::Write,
    path::PathBuf,
};

#[derive(Default)]
pub(crate) struct Catalog {
    pub definitions: Vec<Value>,
    pub state: Value,
    fingerprint: String,
    initialized: bool,
    watch: modules::Watch,
    programs: modules::Programs,
}
fn dir(host: &Host) -> Result<(PathBuf, Option<String>)> {
    let path = std::env::var_os("T3CODE_WORKFLOWS")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| host.state.join("workflows"));
    let path = std::path::absolute(path)?;
    let (dir, only) = if path.extension().is_some_and(|e| e == "ts") {
        (
            path.parent().context("Invalid workflows path")?.to_owned(),
            Some(
                path.file_name()
                    .and_then(|s| s.to_str())
                    .context("Invalid file name")?
                    .to_owned(),
            ),
        )
    } else {
        (path, None)
    };
    ensure!(
        !dir.is_symlink()
            && !dir
                .components()
                .any(|v| v == std::path::Component::ParentDir),
        "Invalid workflow directory"
    );
    if let Some(home) = std::env::home_dir() {
        let live = home.join(".t3");
        let real = dir
            .ancestors()
            .find(|p| p.exists())
            .context("Invalid directory")?
            .canonicalize()?;
        ensure!(
            !dir.starts_with(&live) && !real.starts_with(live.canonicalize().unwrap_or(live)),
            "Use a separate workflows folder in the Rust profile"
        );
    }
    Ok((dir, only))
}
fn allowed(name: &str) -> bool {
    valid_segment(name) && name.ends_with(".ts")
}
fn valid_segment(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && name.len() <= 240
        && name
            .bytes()
            .all(|v| v.is_ascii_alphanumeric() || b"-_.".contains(&v))
}
fn load_program(name: &str, builder: &mut modules::Builder<'_>) -> Result<Vec<Value>> {
    let runtime = builder.load(name)?;
    let mut definitions = runtime.definitions();
    for def in &mut definitions {
        let mut triggers = HashSet::new();
        for trigger in list(def, "triggers") {
            let key = match required(trigger, "kind")? {
                "schedule" => {
                    crate::schedule::clock::next(
                        &trigger["schedule"],
                        Utc::now(),
                        crate::schedule::clock::zone(),
                    )?;
                    trigger["schedule"].to_string()
                }
                "webhook" => required(trigger, "name")?.to_owned(),
                "issues" | "pullRequests" => {
                    required(trigger, "project")?;
                    trigger.to_string()
                }
                _ => bail!("Unknown workflow trigger"),
            };
            ensure!(triggers.insert(key), "Duplicate trigger");
        }
        for v in list(def, "resumeAfter") {
            duration(v)?;
        }
        // Never treat a workflow option as a pre-module checkpoint.
        if let Some(options) = def.as_object_mut() {
            options.remove("program");
        }
        def["file"] = json!(name);
    }
    Ok(definitions)
}
fn key(def: &Value) -> String {
    format!(
        "{}@{}",
        def["name"].as_str().unwrap_or_default(),
        def["version"]
    )
}
pub fn latest(defs: &[Value]) -> Vec<&Value> {
    let mut latest = BTreeMap::new();
    for def in defs {
        let entry = latest
            .entry(def["name"].as_str().unwrap_or(""))
            .or_insert(def);
        if entry["version"].as_u64() < def["version"].as_u64() {
            *entry = def;
        }
    }
    latest.into_values().collect()
}
pub fn find<'a>(defs: &'a [Value], name: &str, version: &Value) -> Option<&'a Value> {
    defs.iter()
        .filter(|d| d["name"] == name && (version.is_null() || d["version"] == *version))
        .max_by_key(|d| d["version"].as_u64())
}
pub fn summary(def: &Value) -> Value {
    let triggers = list(def, "triggers")
        .iter()
        .map(|t| match t["kind"].as_str() {
            Some("webhook") => format!("webhook {}", t["name"].as_str().unwrap_or_default()),
            Some("schedule") => {
                if t["schedule"]["type"] == "interval" {
                    format!(
                        "every {}m",
                        t["schedule"]["everyMs"].as_u64().unwrap_or(0) / 60000
                    )
                } else {
                    format!(
                        "daily at {}",
                        t["schedule"]["timeOfDay"].as_str().unwrap_or_default()
                    )
                }
            }
            _ => format!("{} opened", t["kind"].as_str().unwrap_or_default()),
        })
        .collect::<Vec<_>>();
    let asks = def["asks"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(k, v)| json!({"kind":k,"label":v.as_str().unwrap_or(k)}))
        .collect::<Vec<_>>();
    json!({"name":def["name"],"version":def["version"],"triggers":triggers,"asks":asks})
}
impl Catalog {
    pub fn runtime(&self, def: &Value) -> Result<runtime::Runtime> {
        // Existing checkpoints may predate shared module graphs.
        if let Some(legacy) = def["program"].as_str() {
            return runtime::Runtime::load(legacy);
        }
        self.programs.runtime(required(def, "file")?)
    }
    pub fn revision(&self) -> Value {
        json!({"revision":self.state["revision"].as_u64().unwrap_or_default(),"problem":self.state["problem"]})
    }
    pub fn refresh(&mut self, host: &Host) -> Result<()> {
        let (dir, only) = dir(host)?;
        let mut sources = BTreeMap::new();
        let mut bytes = 0usize;
        if dir.try_exists()? {
            for file in fs::read_dir(&dir)? {
                let f = file?;
                let name = f.file_name().to_string_lossy().into_owned();
                if !allowed(&name)
                    || only.as_ref().is_some_and(|v| v != &name)
                    || !f.file_type()?.is_file()
                {
                    continue;
                }
                ensure!(
                    sources.len() < modules::FILES,
                    "Too many workflow definitions"
                );
                let text =
                    modules::read_module(&dir, &name, modules::TOTAL_BYTES.saturating_sub(bytes))?;
                bytes += text.len();
                sources.insert(name, text);
            }
        }
        let fingerprint = digest(serde_json::to_vec(&(&dir, &only, &sources))?);
        if fingerprint == self.fingerprint && self.watch.unchanged(&dir, bytes) {
            return Ok(());
        }
        if !self.initialized {
            if let Some(previous) = host.database.record("workflow", "catalog")? {
                self.definitions = list(&previous, "definitions").to_vec();
                self.state = previous["state"].clone();
                if let Some(modules) = previous.get("modules") {
                    self.programs = serde_json::from_value(modules.clone())?;
                }
            }
            self.initialized = true;
        }
        let mut valid = Vec::new();
        let mut names = HashSet::new();
        let mut problems = Vec::new();
        let mut files = Vec::new();
        let mut builder = modules::Builder::new(&dir, &sources, bytes);
        for (name, source) in &sources {
            let mut errors = vec![];
            match load_program(name, &mut builder) {
                Ok(values) => {
                    for value in values {
                        let label = key(&value);
                        if !names.insert(label.clone()) {
                            let message = format!("{label} was declared more than once");
                            errors.push(json!({"file":name,"message":message}));
                        }
                        valid.push(value);
                    }
                }
                Err(e) => {
                    let message = e.to_string().chars().take(4096).collect::<String>();
                    errors.push(json!({"file":name,"message":message}));
                }
            }
            problems.extend(errors.clone());
            files.push(json!({"name":name,"source":source,"problems":errors}));
        }
        if problems.is_empty() {
            self.definitions = valid;
            self.programs = builder.programs;
        }
        self.watch = builder.watch;
        for file in &mut files {
            file["workflows"] = json!(
                self.definitions
                    .iter()
                    .filter(|d| d["file"] == file["name"])
                    .map(key)
                    .collect::<Vec<_>>()
            );
        }
        let revision = self.state["revision"].as_u64().unwrap_or_default() + 1;
        let problem = problems.first().map(|v| v["message"].clone());
        self.state = json!({"directory":dir,"single":only.is_some(),"files":files,"problems":problems,
            "revision":revision,"problem":problem});
        host.database.edit_records(|db| {
            records::put(
                db,
                "workflow",
                "catalog",
                &json!({"definitions":self.definitions,"state":self.state,"modules":self.programs}),
            )?;
            super::triggers::reconcile(host, db, &self.definitions)
        })?;
        self.fingerprint = fingerprint;
        Ok(())
    }
    pub fn change(&mut self, host: &Host, input: &Value, delete: bool) -> Result<Value> {
        let (dir, only) = dir(host)?;
        let name = required(input, "name")?;
        ensure!(
            allowed(name) && only.as_deref().is_none_or(|file| file == name),
            "Expected a workflow file name ending in .ts"
        );
        let path = dir.join(name);
        ensure!(
            !path.is_symlink(),
            "Definition files cannot be symbolic links"
        );
        let changed = if delete {
            if path.try_exists()? {
                fs::remove_file(&path)?;
                true
            } else {
                false
            }
        } else {
            let source = input["source"]
                .as_str()
                .context("Missing workflow source")?;
            ensure!(source.len() <= 512 * 1024, "Definition file too large");
            fs::create_dir_all(&dir)?;
            if path.is_file() && fs::read_to_string(&path)? == source {
                false
            } else {
                let mut temp = tempfile::NamedTempFile::new_in(&dir)?;
                temp.write_all(source.as_bytes())?;
                temp.as_file().sync_all()?;
                temp.persist(&path)?;
                true
            }
        };
        self.refresh(host)?;
        Ok(json!({"changed":changed,"problems":self.state["problems"]}))
    }
}
