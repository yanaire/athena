//! Git porcelain for status and worktrees. Diffs never run repository-configured
//! external diff programs. All paths passed from RPC are literal pathspecs.
use crate::{
    digest,
    files::{self, Roots},
    flag, id, now, required,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
    process::Command,
};

mod actions;
mod checkpoints;
pub(crate) mod identity;
mod review;
#[cfg(test)]
mod status_tests;

pub(crate) struct Repo<'a> {
    pub cwd: &'a Path,
    pub index: Option<&'a Path>,
}

/// Format validated local paths for Git, without changing the Rust path used
/// for containment and identity. Git for Windows rejects its slash-normalized
/// form of the extended-length prefix when opening files or linked worktrees.
pub(crate) fn local_path_arg(path: &Path) -> Result<&str> {
    #[cfg(windows)]
    let path = dunce::simplified(path);
    path.to_str().context("Expected a UTF-8 Git path")
}

#[cfg(all(test, windows))]
#[test]
fn git_local_paths_simplify_only_equivalent_windows_paths() {
    assert_eq!(
        local_path_arg(Path::new(r"\\?\C:\Users\Runner\new Worktree")).unwrap(),
        r"C:\Users\Runner\new Worktree"
    );
    let special = r"\\?\C:\Users\end-with-space ";
    assert_eq!(local_path_arg(Path::new(special)).unwrap(), special);
}

impl<'a> Repo<'a> {
    pub fn new(cwd: &'a Path) -> Self {
        Self { cwd, index: None }
    }

    pub fn run(&self, args: &[&str]) -> Result<String> {
        let bytes = self.output(args, &[], &[0])?;
        Ok(String::from_utf8(bytes)?
            .trim_end_matches(['\r', '\n'])
            .to_owned())
    }

    pub fn output(&self, args: &[&str], stdin: &[u8], success: &[i32]) -> Result<Vec<u8>> {
        let mut cmd = Command::new("git");
        if args.first() != Some(&"check-ignore") {
            cmd.arg("--literal-pathspecs");
        }
        cmd.current_dir(self.cwd)
            .args([
                "--no-pager",
                "-c",
                "color.ui=false",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "core.quotePath=false",
            ])
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_NO_LAZY_FETCH", "1")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_OBJECT_DIRECTORY");
        if let Some(index) = self.index {
            cmd.env("GIT_INDEX_FILE", index);
        }
        let subcommand = args.first().copied().unwrap_or("command");
        let timeout = match subcommand {
            "pull" | "fetch" | "push" | "submodule" | "clone" => 300,
            "commit" | "worktree" | "add" => 120,
            _ => 45,
        };
        crate::process::output(
            &mut cmd,
            stdin,
            success,
            timeout,
            32 * 1024 * 1024,
            &format!("Git {subcommand}"),
        )
    }

    pub fn head(&self) -> Option<String> {
        self.run(&["symbolic-ref", "--quiet", "--short", "HEAD"])
            .ok()
    }

    pub fn root(&self) -> Option<PathBuf> {
        let path = PathBuf::from(self.run(&["rev-parse", "--show-toplevel"]).ok()?);
        // Git for Windows emits a drive-letter path with forward slashes,
        // while validated host paths are canonical extended-length paths.
        #[cfg(windows)]
        let path = path.canonicalize().ok()?;
        Some(path)
    }

    pub(crate) fn default_ref(&self) -> Option<String> {
        if let Ok(name) = self.run(&[
            "symbolic-ref",
            "--quiet",
            "--short",
            "refs/remotes/origin/HEAD",
        ]) {
            return Some(name);
        }
        ["main", "master", "trunk"]
            .into_iter()
            .find(|n| {
                self.run(&[
                    "show-ref",
                    "--verify",
                    "--quiet",
                    &format!("refs/heads/{n}"),
                ])
                .is_ok()
            })
            .map(String::from)
    }

    pub(crate) fn commit(&self, name: &str) -> Result<String> {
        ensure!(
            !name.starts_with('-') && !name.is_empty() && name.len() <= 4096,
            "Invalid commit reference"
        );
        self.run(&[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{name}^{{commit}}"),
        ])
    }

    pub(crate) fn check_branch(&self, name: &str) -> Result<()> {
        ensure!(
            !name.starts_with('-') && !name.starts_with('@') && name.len() <= 4096,
            "Invalid Git ref"
        );
        self.run(&["check-ref-format", &format!("refs/heads/{name}")])?;
        Ok(())
    }

    fn refs(&self, input: &Value) -> Result<Value> {
        let Some(root) = self.root() else {
            return Ok(
                json!({"isRepo":false,"hasPrimaryRemote":false,"refs":[],"totalCount":0,"nextCursor":null}),
            );
        };
        let branch = self.head();
        let default = self.default_ref();
        let mut worktrees = HashMap::new();
        let mut path = String::new();
        for line in self
            .run(&["worktree", "list", "--porcelain", "-z"])?
            .split('\0')
        {
            if let Some(dir) = line.strip_prefix("worktree ") {
                path = dir.to_owned();
            }
            if let Some(name) = line.strip_prefix("branch refs/heads/") {
                worktrees.insert(name.to_owned(), path.clone());
            }
        }
        let query = input["query"].as_str().unwrap_or_default().to_lowercase();
        let mut refs = Vec::new();
        let output = self.run(&[
            "for-each-ref",
            "--format=%(refname)%09%(upstream)",
            "refs/heads",
            "refs/remotes",
        ])?;
        let names = output
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .collect::<Vec<_>>();
        let local = names
            .iter()
            .filter_map(|(n, _)| n.strip_prefix("refs/heads/"))
            .collect::<HashSet<_>>();
        for (name, upstream) in &names {
            let remote = name.starts_with("refs/remotes/");
            let name = name.splitn(3, '/').nth(2).context("Invalid reference")?;
            if name.ends_with("/HEAD") || !name.to_lowercase().contains(&query) {
                continue;
            }
            let filter = input["refKind"].as_str();
            if (remote && filter == Some("local")) || (!remote && filter == Some("remote")) {
                continue;
            }
            let bare = name.split_once('/').map(|(_, n)| n).unwrap_or(name);
            if remote
                && filter != Some("remote")
                && !flag(input, "includeMatchingRemoteRefs")
                && local.contains(bare)
            {
                continue;
            }
            let current = !remote && branch.as_deref() == Some(name);
            let primary = default
                .as_deref()
                .is_some_and(|d| d == name || (!remote && d.strip_prefix("origin/") == Some(name)));
            let mut item = json!({"name":name,"current":current,"isRemote":remote,"worktreePath":worktrees.get(name),"isDefault":primary});
            if remote {
                item["remoteName"] = json!(name.split('/').next());
            }
            if !upstream.is_empty() {
                item["upstreamRef"] = json!(upstream);
            }
            refs.push(item);
        }
        refs.sort_by_key(|r| {
            (
                !flag(r, "current"),
                !flag(r, "isDefault"),
                flag(r, "isRemote"),
            )
        });
        let total = refs.len();
        let start = input["cursor"].as_u64().unwrap_or_default() as usize;
        let limit = input["limit"].as_u64().unwrap_or(200).clamp(1, 1000) as usize;
        let page = refs.into_iter().skip(start).take(limit).collect::<Vec<_>>();
        let end = start.saturating_add(page.len());
        Ok(
            json!({"isRepo":true,"isAtRepositoryRoot":root==self.cwd,"refs":page,
            "totalCount":total,"nextCursor":(end<total).then_some(end),
            "hasPrimaryRemote":self.run(&["remote","get-url","origin"]).is_ok()}),
        )
    }

    fn status(&self, input: &Value, stream: bool) -> Result<Value> {
        let root = self.root();
        let mut local = json!({"isRepo":root.is_some(),"hasPrimaryRemote":false,"refName":null,
            "hasWorkingTreeChanges":false,"isDefaultRef":false,
            "workingTree":{"files":[],"insertions":0,"deletions":0}});
        let mut remote = json!({"hasUpstream":false,"aheadCount":0,"behindCount":0,"pr":null});
        if let Some(root) = root {
            let repo = Repo::new(&root);
            let head = repo.head();
            let default = repo.default_ref();
            local["refName"] = json!(head);
            local["isDefaultRef"] = json!(head.as_deref().is_some_and(|h| {
                default
                    .as_deref()
                    .is_some_and(|d| d == h || d.strip_prefix("origin/") == Some(h))
            }));
            local["hasPrimaryRemote"] = json!(repo.run(&["remote", "get-url", "origin"]).is_ok());
            let mut counts = BTreeMap::new();
            let has_head = repo.commit("HEAD").is_ok();
            let base = if has_head { "HEAD" } else { "--cached" };
            for (added, removed, path) in review::numstat(&repo.run(&[
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--no-renames",
                "--numstat",
                "-z",
                base,
                "--",
            ])?) {
                counts.insert(path, (added, removed));
            }
            for path in repo
                .run(&["ls-files", "--others", "--exclude-standard", "-z"])?
                .split_terminator('\0')
            {
                let file = root.join(path);
                let additions = file
                    .symlink_metadata()
                    .ok()
                    .filter(|stat| stat.is_file() && stat.len() <= 1024 * 1024)
                    .filter(|_| counts.len() < 500)
                    .and_then(|_| std::fs::read(&file).ok())
                    .filter(|data| !data.contains(&0))
                    .map(|data| {
                        data.iter().filter(|b| **b == b'\n').count() as u64
                            + u64::from(!data.is_empty() && !data.ends_with(b"\n"))
                    })
                    .unwrap_or_default();
                counts.entry(path.to_owned()).or_insert((additions, 0));
            }
            // HEAD-to-worktree totals omit staged edits that an unstaged
            // change exactly cancels. Keep those paths visible without
            // double-counting the staged part of ordinary mixed edits.
            if has_head {
                for path in repo
                    .run(&[
                        "diff-index",
                        "--cached",
                        "--no-ext-diff",
                        "--no-textconv",
                        "--no-renames",
                        "--name-only",
                        "-z",
                        "HEAD",
                        "--",
                    ])?
                    .split_terminator('\0')
                {
                    counts.entry(path.to_owned()).or_insert((0, 0));
                }
            }
            let (mut added, mut removed) = (0u64, 0u64);
            let mut files = Vec::new();
            for (path, (a, d)) in &counts {
                added += a;
                removed += d;
                if !flag(input, "omitWorkingTreeFiles") {
                    files.push(json!({"path":path,"insertions":a,"deletions":d}));
                }
            }
            local["hasWorkingTreeChanges"] = json!(!counts.is_empty());
            local["workingTree"] = json!({"rootPath":root,"files":files,"insertions":added,"deletions":removed,
                "fileCount":counts.len(),"filesOmitted":flag(input,"omitWorkingTreeFiles"),"filesDigest":digest(serde_json::to_vec(&counts)?)});
            if let Ok(counts) =
                repo.run(&["rev-list", "--left-right", "--count", "HEAD...@{upstream}"])
            {
                let (ahead, behind) = counts
                    .split_once('\t')
                    .context("Invalid upstream summary")?;
                remote["aheadCount"] = json!(ahead.parse::<u64>()?);
                remote["behindCount"] = json!(behind.parse::<u64>()?);
                remote["hasUpstream"] = json!(true);
            }
            if let Some(name) = default.as_ref()
                && let Ok(base) = repo.run(&["merge-base", name, "HEAD"])
            {
                let stats = review::numstat(&repo.run(&[
                    "diff",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--no-renames",
                    "--numstat",
                    "-z",
                    &base,
                    "--",
                ])?);
                local["branchChanges"] = json!({"baseRef":name,"insertions":stats.iter().map(|r|r.0).sum::<u64>(),"deletions":stats.iter().map(|r|r.1).sum::<u64>()});
                remote["aheadOfDefaultCount"] = json!(
                    repo.run(&["rev-list", "--count", &format!("{base}..HEAD")])?
                        .parse::<u64>()?
                );
            }
        }
        if stream {
            return Ok(json!({"_tag":"snapshot","local":local,"remote":remote}));
        }
        local
            .as_object_mut()
            .unwrap()
            .extend(remote.as_object().unwrap().clone());
        Ok(local)
    }
}

pub(crate) fn ignored<'a>(
    cwd: &Path,
    paths: impl Iterator<Item = &'a str>,
) -> Result<HashSet<String>> {
    let mut stdin = Vec::new();
    for path in paths {
        stdin.extend_from_slice(path.as_bytes());
        stdin.push(0);
    }
    if stdin.is_empty() {
        return Ok(HashSet::new());
    }
    let bytes = Repo::new(cwd).output(&["check-ignore", "-z", "--stdin"], &stdin, &[0, 1])?;
    Ok(String::from_utf8(bytes)?
        .split_terminator('\0')
        .map(String::from)
        .collect())
}

pub(crate) fn ignored_files(cwd: &Path) -> Result<Vec<String>> {
    let repo = Repo::new(cwd);
    if repo.root().is_none() {
        return Ok(Vec::new());
    }
    Ok(repo
        .run(&[
            "ls-files",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--directory",
            "--no-empty-directory",
            "-z",
        ])?
        .split_terminator('\0')
        .filter(|p| !p.ends_with('/'))
        .map(String::from)
        .collect())
}

pub fn request(roots: &Roots, state: &Path, method: &str, input: &Value) -> Result<Value> {
    let cwd = roots.cwd(input)?;
    let repo = Repo::new(&cwd);
    if method == "vcs.init" {
        ensure!(
            input["kind"].as_str().is_none_or(|kind| kind == "git"),
            "Only Git is available"
        );
        repo.run(&["init", "--quiet"])?;
        return Ok(Value::Null);
    }
    if let Some(root) = repo.root() {
        roots.resolve(&root)?;
    }
    match method {
        "vcs.refreshStatus" | "subscribeVcsStatus" => {
            repo.status(input, method == "subscribeVcsStatus")
        }
        "subscribeVcsBranch" => Ok(json!({"refName":repo.head(),"isRepo":repo.root().is_some()})),
        "vcs.refreshBranch" => Ok(Value::Null),
        "vcs.listRefs" => repo.refs(input),
        "vcs.createRef" | "vcs.switchRef" => {
            let name = required(input, "refName")?;
            repo.check_branch(name)?;
            if method == "vcs.switchRef" {
                if repo.commit(&format!("refs/remotes/{name}")).is_ok()
                    && repo.commit(&format!("refs/heads/{name}")).is_err()
                {
                    repo.run(&["switch", "--track", name])?;
                    return Ok(json!({"refName":repo.head()}));
                }
                repo.run(&["switch", name])?;
            } else if flag(input, "switchRef") {
                repo.run(&["switch", "-c", name])?;
            } else {
                repo.run(&["branch", name])?;
            }
            Ok(json!({"refName":name}))
        }
        "vcs.createWorktree" => create_worktree(&repo, roots, state, input),
        "vcs.removeWorktree" => {
            let path = roots.resolve(Path::new(required(input, "path")?))?;
            ensure!(
                path != cwd && path != roots.project && path.starts_with(state.join("worktrees")),
                "Only managed worktrees can be removed"
            );
            let name = path.to_str().context("Invalid path")?;
            let mut args = vec!["worktree", "remove"];
            if flag(input, "force") {
                args.push("--force");
            }
            args.extend(["--", name]);
            repo.run(&args)?;
            Ok(Value::Null)
        }
        "vcs.pull" => {
            let before = repo.commit("HEAD")?;
            let upstream = repo.run(&["rev-parse", "--abbrev-ref", "@{upstream}"])?;
            repo.run(&["pull", "--ff-only", "--no-rebase"])?;
            Ok(
                json!({"status":if before==repo.commit("HEAD")? {"skipped_up_to_date"}else{"pulled"},
                "refName":repo.head().context("No branch")?,"upstreamRef":upstream}),
            )
        }
        "review.getDiffPreview" | "review.getDiffFileContents" | "review.getBranchCommits" => {
            let root = repo.root().context("Not a Git repository")?;
            review::request(&Repo::new(&root), method, input)
        }
        _ => bail!("Unsupported Git operation"),
    }
}

fn create_worktree(repo: &Repo, roots: &Roots, state: &Path, input: &Value) -> Result<Value> {
    let name = required(input, "refName")?;
    let new = input["newRefName"].as_str();
    repo.check_branch(name)?;
    let target = match input["path"].as_str() {
        Some(s) => {
            let path = Path::new(s);
            let parent = roots.resolve(path.parent().context("Invalid worktree path")?)?;
            parent.join(path.file_name().context("Invalid worktree path")?)
        }
        None => state.join("worktrees").join(id()),
    };
    ensure!(!target.try_exists()?, "Worktree target already exists");
    let path = target.to_str().context("Invalid worktree path")?;
    if let Some(branch) = new {
        repo.check_branch(branch)?;
        let base = repo.commit(input["baseRefName"].as_str().unwrap_or(name))?;
        repo.run(&["worktree", "add", "-b", branch, "--", path, &base])?;
    } else {
        repo.run(&["worktree", "add", "--", path, name])?;
    }
    Ok(json!({"worktree":{"path":target,"refName":new.unwrap_or(name)}}))
}
