use super::{flag, id, required};
use anyhow::{Context, Result, bail, ensure};
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use ignore::WalkBuilder;
use regex::RegexBuilder;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
};

const MAX_TEXT: usize = 2 * 1024 * 1024;
const MAX_MATCHES: usize = 500;
const MAX_ENTRIES: usize = 20_000;

// The selected project may be the user's home directory. Application
// profiles (including the original install) are not project data. Only
// managed working directories may be selected inside our own profile.
#[derive(Clone)]
struct Profiles {
    state: PathBuf,
    original: Option<PathBuf>,
}
impl Profiles {
    fn new(state: &Path) -> Self {
        let original = std::env::home_dir().map(|home| {
            let home = home.canonicalize().unwrap_or(home);
            let dir = home.join(".t3/userdata");
            dir.canonicalize().unwrap_or(dir)
        });
        Self {
            state: state.to_owned(),
            original,
        }
    }
    fn visible(&self, path: &Path) -> bool {
        if self
            .original
            .as_ref()
            .is_some_and(|dir| path.starts_with(dir))
        {
            return false;
        }
        let Ok(relative) = path.strip_prefix(&self.state) else {
            return true;
        };
        ["worktrees", "projects", "scratch"]
            .iter()
            .any(|dir| relative.starts_with(dir))
    }
}

pub(crate) struct Roots {
    profiles: Profiles,
    pub project: PathBuf,
    folders: std::sync::RwLock<Vec<PathBuf>>,
}

impl Roots {
    pub fn new(project: &Path, allowed: &[PathBuf], state: &Path) -> Result<Self> {
        let profiles = Profiles::new(state);
        let project = project.canonicalize().context("Project does not exist")?;
        ensure!(
            profiles.visible(&project),
            "Select a project outside application data"
        );
        ensure!(project.is_dir(), "Project must be a directory");
        let mut folders = vec![project.clone()];
        for path in allowed {
            let path = path
                .canonicalize()
                .context("Cannot open allowed directory")?;
            ensure!(
                profiles.visible(&path),
                "Select a root outside application data"
            );
            ensure!(path.is_dir(), "Root must be a directory");
            if !folders.contains(&path) {
                folders.push(path);
            }
        }
        Ok(Self {
            project,
            profiles,
            folders: std::sync::RwLock::new(folders),
        })
    }

    pub fn check_project_path(&self, path: &Path) -> Result<()> {
        ensure!(self.profiles.visible(path), "Application data is private");
        Ok(())
    }

    // For a write into a new subfolder, check its closest existing ancestor
    // before create_dir_all can create any directories.
    fn check_entry(&self, cwd: &Path, name: &str) -> Result<()> {
        let path = Path::new(name);
        let rel = path.strip_prefix(cwd).unwrap_or(path);
        let rel = relative(rel.to_str().context("Invalid path")?)?;
        let full = cwd.join(rel);
        for ancestor in full.ancestors() {
            match ancestor.canonicalize() {
                Ok(path) => {
                    self.check_project_path(&path)?;
                    return Ok(());
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound && !ancestor.is_symlink() => continue,
                Err(e) => return Err(e.into()),
            }
        }
        bail!("Invalid project path")
    }

    pub fn allow_selected(&self, folder: PathBuf) -> Result<()> {
        self.check_project_path(&folder)?;
        let mut allowed = self.folders.write().unwrap();
        if !allowed.contains(&folder) {
            allowed.push(folder);
        }
        Ok(())
    }

    pub fn resolve(&self, path: &Path) -> Result<PathBuf> {
        let path = self.project.join(path).canonicalize()?;
        self.check_project_path(&path)?;
        ensure!(
            self.folders
                .read()
                .unwrap()
                .iter()
                .any(|p| path.starts_with(p)),
            "Outside the selected workspace"
        );
        Ok(path)
    }

    pub fn cwd(&self, input: &Value) -> Result<PathBuf> {
        let path = self.resolve(Path::new(required(input, "cwd")?))?;
        ensure!(path.is_dir(), "Invalid working directory");
        Ok(path)
    }

    pub fn request(&self, method: &str, input: &Value) -> Result<Value> {
        match method {
            "filesystem.browse" => return self.browse(input),
            "filesystem.getMetadata" => return self.metadata(input),
            _ => {}
        }
        let cwd = self.cwd(input)?;
        match method {
            "projects.readFile" | "projects.writeFile" => {
                self.check_entry(&cwd, required(input, "relativePath")?)?
            }
            "projects.listEntries" => {
                if let Some(dir) = input["directoryPath"].as_str().filter(|v| !v.is_empty()) {
                    self.check_entry(&cwd, dir)?;
                }
            }
            _ => {}
        }
        let dir = Dir::open_ambient_dir(&cwd, ambient_authority())?;
        match method {
            "projects.listEntries" => list(self, &dir, &cwd, input),
            "projects.searchEntries" => find_paths(&self.profiles, &cwd, input),
            "projects.searchContents" => find_contents(&self.profiles, &dir, &cwd, input),
            "projects.listIgnoredFiles" => ignored_files(self, &cwd, input),
            "projects.readFile" => read(&dir, &cwd, input),
            "projects.writeFile" => write(&dir, input),
            _ => bail!("Unsupported filesystem operation"),
        }
    }

    fn metadata(&self, input: &Value) -> Result<Value> {
        let paths = input["paths"].as_array().context("Expected paths")?;
        ensure!((1..=64).contains(&paths.len()), "Invalid batch size");
        let item = |path: &Value| -> Option<Value> {
            let path = self.resolve(Path::new(path.as_str()?)).ok()?;
            let meta = path.metadata().ok()?;
            Some(if meta.is_file() {
                json!({"kind":"file", "byteLength":meta.len(),
                    "mimeType":mime_guess::from_path(path).first_or_octet_stream().essence_str()})
            } else if meta.is_dir() {
                json!({"kind":"directory"})
            } else {
                json!({"kind":"other"})
            })
        };
        Ok(json!({"entries":paths.iter().map(item).collect::<Vec<_>>()}))
    }

    fn browse(&self, input: &Value) -> Result<Value> {
        let partial = required(input, "partialPath")?;
        let base = input["cwd"]
            .as_str()
            .map(Path::new)
            .unwrap_or(&self.project);
        let full = if partial == "~" || partial.starts_with("~/") {
            std::env::home_dir()
                .context("No home directory")?
                .join(partial.trim_start_matches('~').trim_start_matches('/'))
        } else {
            base.join(partial)
        };
        let (dir, prefix) = if partial.ends_with(['/', '\\']) || partial == "." {
            (full.as_path(), String::new())
        } else {
            (
                full.parent().unwrap_or(&full),
                full.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_lowercase(),
            )
        };
        let parent = dir.canonicalize()?;
        let mut entries = BTreeSet::new();
        if self.resolve(&parent).is_ok() {
            for entry in fs::read_dir(&parent)?.flatten() {
                if !entry.file_type()?.is_dir() || !self.profiles.visible(&entry.path()) {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().into_owned();
                if name != ".git" && name.to_lowercase().starts_with(&prefix) {
                    entries.insert((name, entry.path()));
                }
                if entries.len() >= 512 {
                    break;
                }
            }
        } else {
            // Before reaching an allowed root only show the route to that root.
            for folder in self.folders.read().unwrap().iter() {
                if let Ok(tail) = folder.strip_prefix(&parent)
                    && let Some(Component::Normal(name)) = tail.components().next()
                    && name.to_string_lossy().to_lowercase().starts_with(&prefix)
                {
                    entries.insert((name.to_string_lossy().into_owned(), parent.join(name)));
                }
            }
        }
        Ok(
            json!({"parentPath":parent,"entries":entries.into_iter().map(|(name,path)| json!({"name":name,"fullPath":path})).collect::<Vec<_>>()}),
        )
    }
}

pub(crate) fn relative(path: &str) -> Result<&Path> {
    let name = Path::new(path);
    ensure!(
        !path.is_empty()
            && path.len() <= 4096
            && !path.contains('\0')
            && name.components().all(
                |p| matches!(p, Component::Normal(v) if !v.eq_ignore_ascii_case(".git"))
                    || p == Component::CurDir
            ),
        "Expected a workspace-relative path"
    );
    Ok(name)
}

pub(crate) fn slash(path: &Path) -> String {
    let name = path.to_string_lossy();
    if cfg!(windows) {
        name.replace('\\', "/")
    } else {
        name.into_owned()
    }
}

fn read(dir: &Dir, cwd: &Path, input: &Value) -> Result<Value> {
    let path = required(input, "relativePath")?;
    let rel = Path::new(path)
        .strip_prefix(cwd)
        .unwrap_or_else(|_| Path::new(path));
    let rel = relative(rel.to_str().context("Invalid path")?)?;
    let meta = match dir.metadata(rel) {
        Ok(meta) => meta,
        Err(e) if flag(input, "allowMissing") && e.kind() == io::ErrorKind::NotFound => {
            return Ok(
                json!({"relativePath":path,"contents":"","exists":false,"byteLength":0,"truncated":false}),
            );
        }
        Err(e) => return Err(e.into()),
    };
    ensure!(meta.is_file(), "Expected a regular file");
    let mut bytes = Vec::new();
    dir.open(rel)?
        .take(MAX_TEXT as u64 + 1)
        .read_to_end(&mut bytes)?;
    let truncated = bytes.len() > MAX_TEXT;
    bytes.truncate(MAX_TEXT);
    ensure!(!bytes.contains(&0), "Binary files require an asset URL");
    let text = String::from_utf8_lossy(&bytes);
    Ok(
        json!({"relativePath":path,"contents":text,"byteLength":meta.len(),"truncated":truncated,
        "revision":crate::digest(&bytes),"lossy":matches!(text,std::borrow::Cow::Owned(_))}),
    )
}

fn write(dir: &Dir, input: &Value) -> Result<Value> {
    let path = relative(required(input, "relativePath")?)?;
    let contents = input["contents"].as_str().context("Missing contents")?;
    ensure!(
        contents.len() <= MAX_TEXT,
        "File exceeds the text editor limit"
    );
    let parent = path.parent().context("Invalid path")?;
    let parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };
    dir.create_dir_all(parent)?;
    let folder = dir.open_dir(parent)?;
    let name = path.file_name().context("Missing file name")?;
    let permissions = match folder.symlink_metadata(name) {
        Ok(meta) => {
            ensure!(
                meta.is_file() && !meta.permissions().readonly(),
                "Expected a writable file, not a link"
            );
            Some(meta.permissions())
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    let tmp = format!(".t3code-{}.tmp", id());
    let mut file = folder.open_with(&tmp, OpenOptions::new().create_new(true).write(true))?;
    let save = || -> Result<()> {
        if let Some(permissions) = permissions {
            file.set_permissions(permissions)?;
        }
        file.write_all(contents.as_bytes())?;
        file.sync_all()?;
        drop(file);
        if let Some(expected) = input["expectedRevision"].as_str() {
            let mut previous = Vec::new();
            folder
                .open(name)?
                .take(MAX_TEXT as u64 + 1)
                .read_to_end(&mut previous)?;
            ensure!(
                crate::digest(previous) == expected,
                "The file changed on disk. Reload or save a separate copy."
            );
        }
        if flag(input, "createOnly") {
            folder
                .hard_link(&tmp, &folder, name)
                .context("A new file could not be created. Check whether it already exists.")?;
            folder.remove_file(&tmp)?;
        } else {
            folder.rename(&tmp, &folder, name)?;
        }
        Ok(())
    };
    if let Err(error) = save() {
        let _ = folder.remove_file(&tmp);
        return Err(error);
    }
    Ok(json!({"relativePath":slash(path),"revision":crate::digest(contents)}))
}

fn list(roots: &Roots, dir: &Dir, cwd: &Path, input: &Value) -> Result<Value> {
    let path = input["directoryPath"]
        .as_str()
        .filter(|x| !x.is_empty())
        .unwrap_or(".");
    let path = relative(path)?;
    let mut entries = Vec::new();
    let mut truncated = false;
    for entry in dir.read_dir(path)? {
        let entry = entry?;
        if entry.file_name().eq_ignore_ascii_case(".git") {
            continue;
        }
        let name = if path == Path::new(".") {
            PathBuf::from(entry.file_name())
        } else {
            path.join(entry.file_name())
        };
        if !roots.profiles.visible(&cwd.join(&name))
            || (entry.file_type()?.is_symlink() && roots.resolve(&cwd.join(&name)).is_err())
        {
            continue;
        }
        let Ok(meta) = dir.metadata(&name) else {
            continue;
        };
        if !meta.is_dir() && !meta.is_file() {
            continue;
        }
        entries.push((!meta.is_dir(), slash(&name)));
        if entries.len() >= MAX_ENTRIES {
            truncated = true;
            break;
        }
    }
    entries.sort_unstable();
    let ignored =
        super::git::ignored(cwd, entries.iter().map(|(_, path)| path.as_str())).unwrap_or_default();
    let entries: Vec<_> = entries
        .into_iter()
        .map(|(file, path)| {
            let mut item = json!({"path":path,"kind":if file {"file"} else {"directory"}});
            if ignored.contains(&path) {
                item["ignored"] = json!(true);
            }
            item
        })
        .collect();
    Ok(json!({"entries":entries,"truncated":truncated}))
}

fn walk<'a>(profiles: &Profiles, cwd: &'a Path) -> impl Iterator<Item = (PathBuf, bool)> + 'a {
    let profiles = profiles.clone();
    WalkBuilder::new(cwd)
        .hidden(false)
        .follow_links(false)
        .require_git(false)
        .sort_by_file_name(|a, b| a.cmp(b))
        .filter_entry(move |entry| {
            profiles.visible(entry.path()) && !entry.file_name().eq_ignore_ascii_case(".git")
        })
        .build()
        .filter_map(move |entry| {
            let entry = entry.ok()?;
            let kind = entry.file_type()?;
            if entry.depth() == 0 || !(kind.is_file() || kind.is_dir()) {
                return None;
            }
            Some((
                entry.path().strip_prefix(cwd).ok()?.to_owned(),
                kind.is_file(),
            ))
        })
}

fn limit(input: &Value, max: usize) -> Result<usize> {
    let n = input["limit"].as_u64().context("Expected a limit")? as usize;
    ensure!((1..=max).contains(&n), "Invalid limit");
    Ok(n)
}

fn find_paths(profiles: &Profiles, cwd: &Path, input: &Value) -> Result<Value> {
    let query = input["query"]
        .as_str()
        .context("Expected a query")?
        .trim()
        .to_lowercase();
    ensure!(query.chars().count() <= 256, "Query too long");
    let n = limit(input, 200)?;
    let mut entries = BTreeSet::new();
    let mut truncated = false;
    for (path, file) in walk(profiles, cwd) {
        if flag(input, "imageOnly")
            && (!file
                || !mime_guess::from_path(&path)
                    .first()
                    .is_some_and(|mime| mime.type_() == "image"))
        {
            continue;
        }
        let kind = if file { "file" } else { "directory" };
        if input["kind"].as_str().is_some_and(|v| v != kind) {
            continue;
        }
        let path = slash(&path);
        let lower = path.to_lowercase();
        let basename = lower.rsplit('/').next().unwrap_or_default();
        let rank = if basename == query {
            0
        } else if basename.starts_with(&query) {
            1
        } else if basename.contains(&query) {
            2
        } else if lower.contains(&query) {
            3
        } else {
            let mut chars = lower.chars();
            if !query.chars().all(|needle| chars.any(|c| c == needle)) {
                continue;
            }
            4
        };
        entries.insert((rank, path.len(), path, kind));
        if entries.len() > n {
            entries.pop_last();
            truncated = true;
        }
    }
    let entries = entries
        .into_iter()
        .map(|(_, _, path, kind)| json!({"path":path,"kind":kind}))
        .collect::<Vec<_>>();
    Ok(json!({"entries":entries,"truncated":truncated}))
}

fn find_contents(profiles: &Profiles, dir: &Dir, cwd: &Path, input: &Value) -> Result<Value> {
    let query = input["query"].as_str().context("Missing query")?;
    ensure!(
        !query.is_empty() && query.chars().count() <= 256,
        "Invalid search query"
    );
    let n = limit(input, MAX_MATCHES)?;
    let make_regex = |pattern: String| {
        let pattern = if flag(input, "wholeWord") {
            format!(r"\b(?:{pattern})\b")
        } else {
            pattern
        };
        RegexBuilder::new(&pattern)
            .case_insensitive(!flag(input, "caseSensitive"))
            .size_limit(1 << 20)
            .build()
    };
    let mut fallback = None;
    let regex = if flag(input, "useRegex") {
        match make_regex(query.to_owned()) {
            Ok(r) => r,
            Err(e) => {
                fallback = Some(e.to_string());
                make_regex(regex::escape(query))?
            }
        }
    } else {
        make_regex(regex::escape(query))?
    };
    let mut matches = Vec::new();
    let mut truncated = false;
    let mut bytes = Vec::new();
    let mut budget = 4 * 1024 * 1024;
    'files: for (path, file) in walk(profiles, cwd) {
        if !file {
            continue;
        }
        bytes.clear();
        let Ok(fd) = dir.open(&path) else { continue };
        if fd
            .take(MAX_TEXT as u64 + 1)
            .read_to_end(&mut bytes)
            .is_err()
            || bytes.len() > MAX_TEXT
            || bytes.contains(&0)
        {
            continue;
        }
        let Ok(text) = std::str::from_utf8(&bytes) else {
            continue;
        };
        for (i, line) in text.lines().enumerate() {
            if line.len() > 64 * 1024 {
                continue;
            }
            // Match positions on the wire index JS strings in UTF-16 code units.
            let mut last = 0;
            let mut offset = 0;
            let ranges = regex
                .find_iter(line)
                .filter(|m| !m.is_empty())
                .take(512)
                .map(|m| {
                    let start = offset + line[last..m.start()].encode_utf16().count();
                    offset = start + m.as_str().encode_utf16().count();
                    last = m.end();
                    json!({"start":start,"end":offset})
                })
                .collect::<Vec<_>>();
            if ranges.is_empty() {
                continue;
            }
            let size = line.len() + ranges.len() * 32;
            if matches.len() == n || budget < size {
                truncated = true;
                break 'files;
            }
            budget -= size;
            matches.push(json!({"path":slash(&path),"lineNumber":i+1,"lineContent":line,"matchRanges":ranges}));
        }
    }
    let mut result = json!({"matches":matches,"truncated":truncated});
    if let Some(error) = fallback {
        result["regexFallbackError"] = json!(error);
    }
    Ok(result)
}

fn ignored_files(roots: &Roots, cwd: &Path, input: &Value) -> Result<Value> {
    let query = input["query"].as_str().unwrap_or_default().to_lowercase();
    let mut files = super::git::ignored_files(cwd)?
        .into_iter()
        .filter(|p| p.to_lowercase().contains(&query))
        .filter_map(|p| {
            roots.check_entry(cwd, &p).ok()?;
            let meta = cwd.join(relative(&p).ok()?).symlink_metadata().ok()?;
            meta.is_file()
                .then(|| json!({"path":p,"byteLength":meta.len()}))
        })
        .take(1001)
        .collect::<Vec<_>>();
    let truncated = files.len() > 1000;
    files.truncate(1000);
    Ok(json!({"files":files,"truncated":truncated}))
}

#[cfg(test)]
mod conflicts {
    use super::*;
    #[test]
    fn parent_project_hides_profiles_but_managed_workspaces_remain_available() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap();
        let state = home.join("profile");
        let managed = state.join("projects/Workspace");
        fs::create_dir_all(&managed).unwrap();
        fs::write(state.join("master.key"), "hidden needle").unwrap();
        fs::write(home.join("public.md"), "public needle").unwrap();
        fs::write(managed.join("notes.md"), "available").unwrap();
        let mut roots = Roots::new(&home, std::slice::from_ref(&managed), &state).unwrap();
        let original = home.join(".t3/userdata");
        fs::create_dir_all(&original).unwrap();
        fs::write(original.join("old"), "hidden needle").unwrap();
        roots.profiles.original = Some(original.clone());
        #[cfg(unix)]
        std::os::unix::fs::symlink(&state, home.join("alias")).unwrap();
        assert!(roots.resolve(&state.join("master.key")).is_err());
        assert!(roots.allow_selected(original).is_err());
        let read = |path: &str| {
            roots.request(
                "projects.readFile",
                &json!({"cwd":home,"relativePath":path}),
            )
        };
        assert!(read("profile/master.key").is_err());
        assert!(read(".t3/userdata/old").is_err());
        assert!(read("alias/master.key").is_err());
        assert_eq!(
            read("profile/projects/Workspace/notes.md").unwrap()["contents"],
            "available"
        );
        for dir in ["profile", "alias", ".t3/userdata"] {
            if !home.join(dir).exists() {
                continue;
            }
            assert!(
                roots
                    .request(
                        "projects.listEntries",
                        &json!({"cwd":home,"directoryPath":dir})
                    )
                    .is_err()
            );
            assert!(roots.request("projects.writeFile",&json!({"cwd":home,"relativePath":format!("{dir}/sub/a"),"contents":"secret"})).is_err());
            assert!(!home.join(dir).join("sub").exists());
        }
        let listing = roots
            .request("projects.listEntries", &json!({"cwd":home}))
            .unwrap()
            .to_string();
        assert!(!listing.contains("profile") && !listing.contains("alias"));
        let hits = roots
            .request(
                "projects.searchContents",
                &json!({"cwd":home,"query":"needle","limit":10}),
            )
            .unwrap();
        assert_eq!(hits["matches"].as_array().unwrap().len(), 1);
        assert_eq!(hits["matches"][0]["path"], "public.md");
        let names = roots
            .request(
                "projects.searchEntries",
                &json!({"cwd":home,"query":"master","limit":10}),
            )
            .unwrap();
        assert_eq!(names["entries"], json!([]));
        assert_eq!(
            roots
                .request(
                    "filesystem.getMetadata",
                    &json!({"paths":[state.join("master.key")]})
                )
                .unwrap()["entries"],
            json!([null])
        );
    }
    #[test]
    fn new_file_save_cannot_overwrite_a_concurrent_creation() {
        let tmp = tempfile::tempdir().unwrap();
        let root = Dir::open_ambient_dir(tmp.path(), cap_std::ambient_authority()).unwrap();
        let mut data = json!({"relativePath":"test.rs","createOnly":true,"contents":"first"});
        write(&root, &data).unwrap();
        data["contents"] = json!("second");
        assert!(write(&root, &data).is_err());
        assert_eq!(root.read_to_string("test.rs").unwrap(), "first");
        assert_eq!(root.entries().unwrap().count(), 1);
    }
}
