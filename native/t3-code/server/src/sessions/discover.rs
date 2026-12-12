use super::*;
use rusqlite::OpenFlags;
use std::{
    env, fs,
    io::{Seek, SeekFrom},
};
use walkdir::WalkDir;

pub(super) struct File {
    pub instance: String,
    pub driver: String,
    pub path: PathBuf,
    pub home: PathBuf,
    pub cwd: PathBuf,
    pub project: PathBuf,
    pub worktree: bool,
    pub modified: SystemTime,
    pub fingerprint: String,
}
#[derive(Default)]
pub(super) struct Catalog {
    pub files: Vec<File>,
    pub names: HashMap<(String, String), String>,
    pub rollouts: HashMap<(String, String), PathBuf>,
    truncated: bool,
}
fn absolute(text: &str) -> Option<PathBuf> {
    if text.starts_with("//") || text.starts_with("\\\\") {
        return None;
    }
    let p = if let Some(rest) = text.strip_prefix("~/") {
        env::home_dir()?.join(rest)
    } else {
        PathBuf::from(text)
    };
    p.is_absolute().then_some(p)
}
fn provider_home(driver: &str, profile: &Value) -> Option<PathBuf> {
    let (env_key, default) = match driver {
        "codex" => ("CODEX_HOME", ".codex"),
        "claudeAgent" => ("CLAUDE_CONFIG_DIR", ".claude"),
        "pi" => ("PI_CODING_AGENT_DIR", ".pi/agent"),
        _ => return None,
    };
    let mut home = absolute(s(profile, "homePath"))
        .or_else(|| env::var(env_key).ok().and_then(|v| absolute(&v)))
        .or_else(|| Some(env::home_dir()?.join(default)))?;
    for entry in profile["environment"].as_array().into_iter().flatten() {
        if entry["name"] == env_key {
            home = absolute(s(entry, "value")).or_else(|| {
                env::var(s(&entry["secret"], "reference"))
                    .ok()
                    .and_then(|s| absolute(&s))
            })?;
        }
    }
    home.canonicalize().ok()
}
fn latest_index(root: &Path) -> Option<HashMap<String, String>> {
    let path = root.join("session_index.jsonl");
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    let mut file = fs::File::open(path).ok()?;
    file.seek(SeekFrom::Start(meta.len().saturating_sub(1024 * 1024)))
        .ok()?;
    let mut content = Vec::new();
    file.take(1024 * 1024).read_to_end(&mut content).ok()?;
    Some(
        content
            .split(|c| *c == b'\n')
            .filter_map(|line| {
                let v = serde_json::from_slice::<Value>(line).ok()?;
                Some((
                    required(&v, "id").ok()?.into(),
                    required(&v, "thread_name")
                        .ok()?
                        .trim()
                        .chars()
                        .take(256)
                        .collect(),
                ))
            })
            .collect(),
    )
}
fn relocated(root: &Path) -> Result<HashMap<String, Vec<PathBuf>>> {
    let file = root.join("state_5.sqlite");
    ensure!(file.symlink_metadata()?.is_file(), "Invalid provider index");
    let db = Connection::open_with_flags(
        file,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    db.busy_timeout(Duration::from_millis(100))?;
    db.execute_batch("PRAGMA query_only=ON;PRAGMA trusted_schema=OFF;")?;
    let mut q=db.prepare("SELECT threads.id, project_roots.path FROM threads JOIN project_roots ON project_roots.project_id=threads.project_id
        ORDER BY threads.rowid DESC,project_roots.position LIMIT 100000")?;
    let mut rows = q.query([])?;
    let mut result = HashMap::<String, Vec<PathBuf>>::new();
    while let Some(row) = rows.next()? {
        if let (Ok(key), Ok(path)) = (row.get::<_, String>(0), row.get::<_, String>(1))
            && let Some(p) = absolute(&path)
        {
            result.entry(key).or_default().push(p);
        }
    }
    Ok(result)
}
pub(super) fn signature(meta: &fs::Metadata) -> String {
    #[cfg(unix)]
    let identity = {
        use std::os::unix::fs::MetadataExt;
        (meta.dev(), meta.ino())
    };
    #[cfg(not(unix))]
    let identity = meta.created().ok();
    format!("{identity:?}:{}:{:?}", meta.len(), meta.modified().ok())
}
pub(super) fn reader(path: &Path, home: &Path, stamp: Option<&str>) -> Result<Box<dyn Read>> {
    let relative = path.strip_prefix(home)?;
    let root = cap_std::fs::Dir::open_ambient_dir(home, cap_std::ambient_authority())?;
    ensure!(
        root.symlink_metadata(relative)?.is_file(),
        "Not a transcript"
    );
    let f = root.open(relative)?.into_std();
    let meta = f.metadata()?;
    ensure!(
        meta.is_file() && stamp.is_none_or(|s| s == signature(&meta)),
        "Transcript changed"
    );
    if path.extension().is_some_and(|ext| ext == "zst") {
        Ok(Box::new(
            ruzstd::decoding::StreamingDecoder::new(BufReader::new(f))
                .map_err(|_| anyhow::anyhow!("Invalid compressed transcript"))?,
        ))
    } else {
        Ok(Box::new(f))
    }
}
fn small(path: &Path) -> Option<String> {
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > 1024 * 1024 {
        return None;
    }
    let mut text = String::new();
    fs::File::open(path)
        .ok()?
        .take(1024 * 1024)
        .read_to_string(&mut text)
        .ok()?;
    Some(text)
}
fn worktree(cwd: &Path) -> Option<PathBuf> {
    // Require both directions of a linked checkout. Never follow an arbitrary gitdir pointer in a transcript.
    let file = cwd.join(".git");
    let text = small(&file)?;
    let ref_path = text.trim().strip_prefix("gitdir:")?.trim();
    let pointer = cwd.join(ref_path).canonicalize().ok()?;
    let linked = pointer.parent()?;
    if linked.file_name()? != "worktrees" {
        return None;
    }
    let git = linked.parent()?;
    if git.file_name()? != ".git" {
        return None;
    }
    let back = small(&pointer.join("gitdir"))?;
    if pointer.join(back.trim()).canonicalize().ok()? != file {
        return None;
    }
    git.parent().map(Path::to_path_buf)
}
fn identity(cwd: &Path) -> Value {
    let git = cwd.join(".git");
    if !git.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return Value::Null;
    }
    let mut result = json!({"remoteKey":null,"repository":null});
    let mut section = false;
    for line in small(&git.join("config"))
        .unwrap_or_default()
        .lines()
        .map(str::trim)
    {
        if line.starts_with('[') {
            section = line.eq_ignore_ascii_case("[remote \"origin\"]");
            continue;
        }
        if !section {
            continue;
        }
        let Some((name, value)) = line.split_once('=') else {
            continue;
        };
        if !name.trim().eq_ignore_ascii_case("url") {
            continue;
        }
        let value = value.trim().trim_matches('"');
        let parsed = url::Url::parse(value)
            .ok()
            .filter(|u| matches!(u.scheme(), "http" | "https" | "ssh" | "git"));
        let pair = if let Some(url) = &parsed {
            url.host_str().map(|host| (host, url.path()))
        } else {
            value
                .split_once(':')
                .map(|(s, path)| (s.rsplit('@').next().unwrap_or_default(), path))
        };
        if let Some((host, path)) = pair {
            let repo = path.trim_matches('/').trim_end_matches(".git");
            if repo.contains('/')
                && !repo.contains(['?', '#', '@', ':'])
                && !host.contains(['/', '@'])
            {
                result["remoteKey"] = json!(format!("{host}/{repo}").to_lowercase());
                result["repository"] = json!(repo);
            }
        }
        break;
    }
    result
}
fn rollout_id(path: &Path) -> Option<String> {
    let name = path
        .file_name()?
        .to_str()?
        .trim_end_matches(".zst")
        .trim_end_matches(".jsonl");
    let id = name.get(name.len().checked_sub(36)?..)?;
    uuid::Uuid::parse_str(id).ok().map(|_| id.to_owned())
}

fn scan_prefix(
    path: &Path,
    home: &Path,
    stamp: &str,
    budget: &mut u64,
) -> Option<(String, PathBuf)> {
    let limit = (*budget).min(1024 * 1024);
    let mut lines = BufReader::new(reader(path, home, Some(stamp)).ok()?.take(limit));
    let mut id = String::new();
    let mut buf = Vec::new();
    for _ in 0..1000 {
        buf.clear();
        let bytes = lines.read_until(b'\n', &mut buf).ok()?;
        *budget = budget.saturating_sub(bytes as u64);
        if bytes == 0 {
            return None;
        }
        let Ok(v) = serde_json::from_slice::<Value>(&buf) else {
            continue;
        };
        if v["type"] == "session_meta" {
            if v["payload"]["source"]["subagent"].is_object() {
                return None;
            }
            id = v["payload"]["id"]
                .as_str()
                .or(v["payload"]["session_id"].as_str())
                .unwrap_or("")
                .into();
        }
        let cwd = s(&v, "cwd");
        if let Some(path) = absolute(if cwd.is_empty() {
            s(&v["payload"], "cwd")
        } else {
            cwd
        }) {
            return Some((id, path));
        }
    }
    None
}
impl Catalog {
    pub(super) fn scan(config: &Value) -> Result<Self> {
        let mut found = Self::default();
        let mut seen = HashSet::new();
        let mut instances = BTreeSet::from(["codex", "claudeAgent", "pi"]);
        instances.extend(
            config["providerInstances"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(k, _)| k.as_str()),
        );
        let mut counts = HashMap::<String, (usize, u64)>::new();
        for instance in instances {
            let Ok(driver) = providers::driver(config, instance) else {
                continue;
            };
            let Some(home) = provider_home(&driver, &providers::config(config, instance)) else {
                continue;
            };
            if !seen.insert((driver.clone(), home.clone())) {
                continue;
            }
            let codex = driver == "codex";
            let claude = driver == "claudeAgent";
            let state = if codex {
                for (id, title) in latest_index(&home).unwrap_or_default() {
                    found.names.insert((instance.to_string(), id), title);
                }
                relocated(&home).unwrap_or_default()
            } else {
                HashMap::new()
            };
            let (left, budget) = counts
                .entry(driver.clone())
                .or_insert((5000, 64 * 1024 * 1024));
            let mut paths = Vec::new();
            for folder in if codex {
                &["sessions", "archived_sessions"][..]
            } else if claude {
                &["projects"][..]
            } else {
                &["sessions"][..]
            } {
                let dir = home.join(folder);
                if !dir.symlink_metadata().is_ok_and(|m| m.is_dir()) {
                    continue;
                }
                let walker = WalkDir::new(dir)
                    .max_depth(if codex { 5 } else { 2 })
                    .follow_links(false)
                    .sort_by(|a, b| b.file_name().cmp(a.file_name()));
                for (n, entry) in walker.into_iter().flatten().enumerate() {
                    if n >= 20000 {
                        found.truncated = true;
                        break;
                    }
                    if !entry.file_type().is_file() {
                        continue;
                    }
                    let Some(name) = entry.file_name().to_str() else {
                        continue;
                    };
                    if !(name.ends_with(".jsonl") || codex && name.ends_with(".jsonl.zst"))
                        || codex && !name.starts_with("rollout-")
                    {
                        continue;
                    }
                    let path = entry.path();
                    if codex && let Some(id) = rollout_id(path) {
                        found
                            .rollouts
                            .entry((instance.into(), id))
                            .or_insert_with(|| path.into());
                    }
                    if *folder == "archived_sessions" {
                        continue;
                    }
                    let Ok(meta) = entry.metadata() else { continue };
                    let Ok(modified) = meta.modified() else {
                        continue;
                    };
                    paths.push((modified, path.to_owned(), signature(&meta)));
                }
            }
            paths.sort_by_key(|a| std::cmp::Reverse(a.0));
            for (modified, path, fingerprint) in paths {
                if *left == 0 || *budget == 0 {
                    found.truncated = true;
                    break;
                }
                *left -= 1;
                let Some((key, original)) = scan_prefix(&path, &home, &fingerprint, budget) else {
                    continue;
                };
                let candidates = state
                    .get(&key)
                    .map(Vec::as_slice)
                    .unwrap_or_else(|| std::slice::from_ref(&original));
                let Some(cwd) = candidates
                    .iter()
                    .find_map(|p| p.canonicalize().ok().filter(|p| p.is_dir()))
                else {
                    continue;
                };
                let project = worktree(&cwd).unwrap_or_else(|| cwd.clone());
                found.files.push(File {
                    instance: instance.into(),
                    driver: driver.clone(),
                    path,
                    home: home.clone(),
                    worktree: project != cwd,
                    project,
                    cwd,
                    modified,
                    fingerprint,
                });
            }
        }
        found.files.sort_by_key(|a| std::cmp::Reverse(a.modified));
        Ok(found)
    }
    pub(super) fn candidates(&self, host: &Host) -> Result<Value> {
        let dirs = project_dirs(host)?;
        let mut merged = BTreeMap::<&Path, (BTreeSet<&str>, u64, SystemTime)>::new();
        for f in &self.files {
            let entry = merged
                .entry(&f.project)
                .or_insert_with(|| (BTreeSet::new(), 0, f.modified));
            entry.0.insert(&f.driver);
            entry.1 += 1;
        }
        let mut rows = Vec::new();
        for (path, (sources, count, at)) in merged {
            let mut row = json!({"path":path,"sources":sources,"threadCount":count,"lastActiveAt":as_time(at),"alreadyImported":dirs.contains_key(path),
                "title":path.file_name().and_then(|v|v.to_str()).unwrap_or("Project"),"git":identity(path)});
            if let Some(project) = dirs.get(path) {
                row["projectId"] = json!(project);
            }
            rows.push(row);
        }
        rows.sort_by(|a, b| {
            s(b, "lastActiveAt")
                .cmp(s(a, "lastActiveAt"))
                .then_with(|| s(a, "path").cmp(s(b, "path")))
        });
        Ok(json!({"candidates":rows,"scannedAt":now(),"truncated":self.truncated}))
    }
}
