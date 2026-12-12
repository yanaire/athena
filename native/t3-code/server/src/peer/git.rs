//! Thread movement never checks out over a project. The source's index and
//! working tree become separate commits on the same tip, in a temporary
//! bundle. The destination restores both in a new managed worktree.
use super::*;
use crate::git::{Repo, local_path_arg};
use std::{
    fs,
    path::{Path, PathBuf},
};
const LIMIT: u64 = 50 * 1024 * 1024;

fn run(repo: &Repo<'_>, args: &[&str]) -> Result<String> {
    let mut argv = vec![
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "submodule.recurse=false",
        "-c",
        "fetch.fsckObjects=true",
        "-c",
        "protocol.ext.allow=never",
        "-c",
        "gc.auto=0",
        "-c",
        "user.name=T3 Code",
        "-c",
        "user.email=t3-code@localhost",
    ];
    argv.extend_from_slice(args);
    repo.run(&argv).with_context(|| {
        format!(
            "Git {} failed during handoff",
            args.first().unwrap_or(&"operation")
        )
    })
}
fn text(path: &Path) -> Result<&str> {
    path.to_str().context("Expected a UTF-8 worktree path")
}
fn verify_id(id: &str) -> Result<()> {
    ensure!(
        (1..=128).contains(&id.len())
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)),
        "Invalid handoff ID"
    );
    Ok(())
}
fn oid(id: &str) -> Result<&str> {
    ensure!(
        matches!(id.len(), 40 | 64) && id.bytes().all(|b| b.is_ascii_hexdigit()),
        "Invalid Git object ID"
    );
    Ok(id)
}
fn reference(id: &str, kind: &str) -> String {
    format!("refs/t3code/handoff/{id}/{kind}")
}
struct Refs<'a> {
    repo: &'a Repo<'a>,
    refs: Vec<(String, String)>,
}
impl Refs<'_> {
    fn add(&mut self, key: String, value: &str) -> Result<()> {
        run(self.repo, &["update-ref", &key, value, ""])?;
        self.refs.push((key, value.into()));
        Ok(())
    }
}
impl Drop for Refs<'_> {
    fn drop(&mut self) {
        for (key, value) in self.refs.drain(..) {
            let _ = run(self.repo, &["update-ref", "-d", &key, &value]);
        }
    }
}

pub(super) struct Package {
    pub bytes: Vec<u8>,
    pub meta: Value,
}

fn snapshot(repo: &Repo<'_>, tip: &str) -> Result<String> {
    let tree = run(repo, &["write-tree"])?;
    run(
        repo,
        &["commit-tree", &tree, "-p", tip, "-m", "T3 Code handoff"],
    )
}
fn check_tree(repo: &Repo<'_>, snapshot: &str) -> Result<()> {
    let links = run(repo, &["ls-tree", "-r", snapshot])?;
    ensure!(
        !links.lines().any(|line| line.starts_with("160000 ")),
        "The project contains submodules. Move the conversation after opening its dependencies on the destination."
    );
    let mut cmd = vec![
        "grep",
        "-I",
        "-l",
        "-F",
        "-e",
        "version https://git-lfs.github.com/spec/v1",
        snapshot,
        "--",
    ];
    cmd.splice(0..0, ["-c", "core.hooksPath=/dev/null"]);
    let matches = repo.output(&cmd, &[], &[0, 1])?;
    // A repository can mention the LFS header in source or docs. Check only
    // small, actual pointer blobs before declining a move.
    if !matches.is_empty() {
        for line in String::from_utf8_lossy(&matches).lines() {
            if let Some((_, path)) = line.split_once(':') {
                let name = format!("{snapshot}:{path}");
                if let Ok(len) = run(repo, &["cat-file", "-s", &name])
                    && len.parse::<usize>().is_ok_and(|n| n <= 1024)
                {
                    let pointer = run(repo, &["cat-file", "blob", &name])?;
                    ensure!(
                        !(pointer.starts_with("version https://git-lfs.github.com/spec/v1")
                            && pointer.contains("\noid sha256:")),
                        "The move contains a Git LFS pointer. Sync the large files before moving."
                    );
                }
            }
        }
    }
    Ok(())
}

fn package(root: &Path, id: &str) -> Result<Package> {
    verify_id(id)?;
    let repo = Repo::new(root);
    ensure!(
        repo.root().as_deref() == Some(root),
        "The handoff must start at a repository root"
    );
    let tip = repo
        .commit("HEAD")
        .context("Make the first commit before moving this thread")?;
    let branch = repo.head();
    let scratch = tempfile::tempdir()?;
    let index = scratch.path().join("index");
    let original = PathBuf::from(run(
        &repo,
        &["rev-parse", "--path-format=absolute", "--git-path", "index"],
    )?);
    let staged_repo = Repo {
        cwd: root,
        index: Some(&index),
    };
    if original.try_exists()? {
        ensure!(
            fs::symlink_metadata(&original)?.is_file(),
            "Invalid Git index"
        );
        fs::copy(&original, &index)?;
    } else {
        run(&staged_repo, &["read-tree", &tip])?;
    }
    let staged = snapshot(&staged_repo, &tip).context("Resolve staged conflicts before moving")?;
    run(&staged_repo, &["add", "--all", "--", "."])?;
    let snapshot = snapshot(&staged_repo, &tip)?;
    check_tree(&repo, &snapshot)?;
    check_tree(&repo, &staged)?;
    ensure!(
        tip == repo.commit("HEAD")? && branch == repo.head(),
        "The branch changed during handoff"
    );
    let snap_ref = reference(id, "snapshot");
    let index_ref = reference(id, "index");
    let mut refs = Refs {
        repo: &repo,
        refs: vec![],
    };
    refs.add(snap_ref.clone(), &snapshot)?;
    refs.add(index_ref.clone(), &staged)?;
    let bundle = scratch.path().join("work.bundle");
    run(
        &repo,
        &[
            "bundle",
            "create",
            local_path_arg(&bundle)?,
            &snap_ref,
            &index_ref,
            "--not",
            "--remotes=origin",
        ],
    )?;
    ensure!(
        fs::metadata(&bundle)?.len() <= LIMIT,
        "Over 50 MiB of unpushed work. Push the branch first."
    );
    let bytes = fs::read(&bundle)?;
    Ok(Package {
        bytes,
        meta: json!({"branch":branch,"tip":tip,"snapshot":snapshot}),
    })
}

pub(super) fn pack(host: &Host, thread: &str, id: &str) -> Result<Option<Package>> {
    let _guard = host.git_lock.lock().map_err(|_| storage())?;
    let (root, project, task) = host.database.read(|db| {
        let p = crate::db::Projection::load(db, thread)?;
        let root = host.thread_cwd(db, &p)?;
        let project = crate::db::project(db, required(&p.0["thread"], "projectId")?)?;
        let task = records::read(db, "task-folders", text(&root)?)?;
        Ok((root, project, task))
    })?;
    ensure!(
        !host.state.starts_with(&root),
        "Move the T3 profile outside the project first"
    );
    let folders = if let Some(task) = task {
        rows(&task, "repositories")
            .iter()
            .filter_map(|r| r["worktreePath"].as_str().map(PathBuf::from))
            .collect::<Vec<_>>()
    } else if host.project_root(&project)? == root {
        rows(&project, "trackedFolders")
            .iter()
            .filter_map(|r| r["path"].as_str().map(PathBuf::from))
            .collect()
    } else {
        vec![]
    };
    for folder in folders {
        let folder = host.roots.resolve(&folder)?;
        let repo = Repo::new(&folder);
        if folder != root && repo.root().as_deref() == Some(&folder) {
            ensure!(
                run(
                    &repo,
                    &["status", "--porcelain", "--untracked-files=normal"]
                )?
                .is_empty(),
                "A second repository has uncommitted changes. Save that work before moving."
            );
        }
    }
    if Repo::new(&root).root().as_deref() != Some(&root) {
        return Ok(None);
    }
    package(&root, id).map(Some)
}

pub(super) struct Landing {
    root: PathBuf,
    pub path: PathBuf,
    pub branch: String,
    tip: String,
    keep: bool,
}
impl Landing {
    pub fn keep(&mut self) {
        self.keep = true;
    }
}
impl Drop for Landing {
    fn drop(&mut self) {
        if !self.keep {
            let repo = Repo::new(&self.root);
            if let Ok(path) = local_path_arg(&self.path)
                && run(&repo, &["worktree", "remove", "--force", "--", path]).is_ok()
            {
                let _ = run(
                    &repo,
                    &[
                        "update-ref",
                        "-d",
                        &format!("refs/heads/{}", self.branch),
                        &self.tip,
                    ],
                );
            }
        }
    }
}

fn verify_parent(repo: &Repo<'_>, sha: &str, tip: &str) -> Result<()> {
    ensure!(
        run(repo, &["rev-list", "--parents", "-n", "1", oid(sha)?])? == format!("{sha} {tip}"),
        "The handoff snapshot has a different parent"
    );
    Ok(())
}
pub(super) fn unpack(
    root: &Path,
    directory: &Path,
    id: &str,
    file: &Path,
    meta: &Value,
) -> Result<Landing> {
    verify_id(id)?;
    let repo = Repo::new(root);
    ensure!(
        repo.root().as_deref() == Some(root),
        "Choose a Git project for this handoff"
    );
    let tip = oid(required(meta, "tip")?)?;
    let snapshot = oid(required(meta, "snapshot")?)?;
    let snap_ref = reference(id, "snapshot");
    let index_ref = reference(id, "index");
    let md = fs::symlink_metadata(file)?;
    ensure!(
        md.is_file() && md.len() <= LIMIT,
        "Missing or oversized Git bundle"
    );
    let bundle = local_path_arg(file)?;
    let heads = run(&repo, &["bundle", "list-heads", bundle])?;
    let head = |name: &str| {
        heads
            .lines()
            .filter_map(|line| line.split_once(' '))
            .find(|(_, r)| *r == name)
            .map(|(sha, _)| sha)
    };
    ensure!(
        head(&snap_ref) == Some(snapshot),
        "The bundle does not match the snapshot"
    );
    let staged = head(&index_ref);
    if let Some(value) = staged {
        oid(value)?;
    }
    if run(&repo, &["bundle", "verify", bundle]).is_err() {
        run(
            &repo,
            &[
                "fetch",
                "--no-tags",
                "--no-recurse-submodules",
                "--no-write-fetch-head",
                "origin",
            ],
        )
        .context("The receiving project is missing the base commits. Fetch them first.")?;
        run(&repo, &["bundle", "verify", bundle])?;
    }
    let mut args = vec![
        "fetch",
        "--no-tags",
        "--no-recurse-submodules",
        "--no-write-fetch-head",
        "--no-auto-maintenance",
        bundle,
        &snap_ref,
    ];
    if staged.is_some() {
        args.push(&index_ref);
    }
    run(&repo, &args)?;
    verify_parent(&repo, snapshot, tip)?;
    check_tree(&repo, snapshot)?;
    if let Some(index) = staged {
        verify_parent(&repo, index, tip)?;
        check_tree(&repo, index)?;
    }
    let existing = run(&repo, &["worktree", "list", "--porcelain"])?;
    let mut branch = meta["branch"]
        .as_str()
        .filter(|name| {
            repo.check_branch(name).is_ok()
                && !name.starts_with("refs/")
                && !existing
                    .lines()
                    .any(|line| line.strip_prefix("branch refs/heads/") == Some(*name))
                && repo.commit(&format!("refs/heads/{name}")).is_err()
        })
        .unwrap_or_default()
        .to_owned();
    if branch.is_empty() {
        branch = format!("t3-move/{}", crate::id());
    }
    let dir = directory.canonicalize()?;
    ensure!(dir == directory, "Managed directory moved");
    let path = dir.join(crate::id());
    ensure!(
        !path.try_exists()? && !path.is_symlink(),
        "Worktree destination already exists"
    );
    run(
        &repo,
        &[
            "worktree",
            "add",
            "--no-checkout",
            "-b",
            &branch,
            "--",
            local_path_arg(&path)?,
            tip,
        ],
    )?;
    let result = Landing {
        root: root.to_owned(),
        path,
        branch,
        tip: tip.into(),
        keep: false,
    };
    let work = Repo::new(&result.path);
    run(&work, &["read-tree", "--reset", "-u", snapshot])?;
    run(&work, &["read-tree", "--reset", staged.unwrap_or(tip)])?;
    ensure!(work.commit("HEAD")? == tip, "Worktree HEAD changed");
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn move_preserves_staging_and_primary_checkouts() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        let a = dir.join("a");
        let b = dir.join("b");
        for path in [&a, &b] {
            fs::create_dir(path).unwrap();
            let repo = Repo::new(path);
            run(&repo, &["init", "-b", "main"]).unwrap();
            run(&repo, &["config", "core.autocrlf", "false"]).unwrap();
            assert_eq!(repo.root().as_deref(), Some(path.as_path()));
        }
        let repo = Repo::new(&a);
        fs::write(a.join("tracked.txt"), "old\n").unwrap();
        fs::write(a.join(".gitignore"), "*.secret\n").unwrap();
        run(&repo, &["add", "--all"]).unwrap();
        run(&repo, &["commit", "-m", "base"]).unwrap();
        fs::write(a.join("tracked.txt"), "staged\n").unwrap();
        run(&repo, &["add", "--", "tracked.txt"]).unwrap();
        fs::write(a.join("tracked.txt"), "more\n").unwrap();
        fs::write(a.join("untracked"), [0, 1, 2, 3]).unwrap();
        fs::write(a.join("ignored.secret"), "ignored").unwrap();
        let before = run(&repo, &["status", "--porcelain"]).unwrap();
        let original = fs::read(a.join(".git/index")).unwrap();
        let pack = package(&a, "move123").unwrap();
        assert_eq!(original, fs::read(a.join(".git/index")).unwrap());
        assert_eq!(before, run(&repo, &["status", "--porcelain"]).unwrap());
        assert!(
            run(&repo, &["for-each-ref", "refs/t3code/handoff"])
                .unwrap()
                .is_empty()
        );
        let bundle = dir.join("move.bundle");
        fs::write(&bundle, pack.bytes).unwrap();
        assert!(unpack(&b, &dir, "other", &bundle, &pack.meta).is_err());
        let mut meta = pack.meta.clone();
        meta["tip"] = meta["snapshot"].clone();
        assert!(unpack(&b, &dir, "move123", &bundle, &meta).is_err());
        let checkout = unpack(&b, &dir, "move123", &bundle, &pack.meta).unwrap();
        assert_ne!(checkout.branch, "main");
        let moved = Repo::new(&checkout.path);
        assert_eq!(before, run(&moved, &["status", "--porcelain"]).unwrap());
        assert_eq!(run(&moved, &["show", ":tracked.txt"]).unwrap(), "staged");
        assert_eq!(
            fs::read_to_string(checkout.path.join("tracked.txt")).unwrap(),
            "more\n"
        );
        assert_eq!(
            fs::read(checkout.path.join("untracked")).unwrap(),
            [0, 1, 2, 3]
        );
        assert!(!checkout.path.join("ignored.secret").exists());
        assert!(!b.join("tracked.txt").exists());
        let folder = checkout.path.clone();
        drop(checkout);
        assert!(!folder.exists());
    }
}
