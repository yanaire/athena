use super::*;
use std::fs;

const DIFF_LIMIT: usize = 8 * 1024 * 1024;

pub(super) fn numstat(output: &str) -> Vec<(u64, u64, String)> {
    output
        .split_terminator('\0')
        .filter_map(|row| {
            let mut fields = row.splitn(3, '\t');
            let a = fields.next()?.parse().unwrap_or(0);
            let d = fields.next()?.parse().unwrap_or(0);
            Some((a, d, fields.next()?.to_owned()))
        })
        .collect()
}

fn contents(repo: &Repo<'_>, input: &Value) -> Result<Value> {
    let old = required(input, "oldPath")?;
    let new = required(input, "newPath")?;
    files::relative(old)?;
    files::relative(new)?;
    let kind = required(input, "changeType")?;
    let blob = |rev: &str, path: &str| -> Result<String> {
        let sha = repo.commit(rev)?;
        let bytes = repo.output(&["cat-file", "blob", &format!("{sha}:{path}")], &[], &[0])?;
        ensure!(
            bytes.len() <= DIFF_LIMIT && !bytes.contains(&0),
            "Cannot display this file as text"
        );
        Ok(String::from_utf8(bytes)?)
    };
    let before = if kind == "new" {
        String::new()
    } else {
        blob(input["baseRef"].as_str().unwrap_or("HEAD"), old)?
    };
    let after = if kind == "deleted" {
        String::new()
    } else if input["sourceKind"] == "commit" {
        blob(required(input, "headRef")?, new)?
    } else {
        let path = repo.cwd.join(new);
        let meta = path.symlink_metadata()?;
        ensure!(
            meta.is_file()
                && meta.len() <= DIFF_LIMIT as u64
                && path.canonicalize()?.starts_with(repo.cwd),
            "Invalid diff file"
        );
        fs::read_to_string(path)?
    };
    Ok(json!({"oldContents":before,"newContents":after}))
}

fn base(repo: &Repo<'_>, input: &Value) -> Result<(Option<String>, String)> {
    let name = input["baseRef"]
        .as_str()
        .map(String::from)
        .or_else(|| repo.default_ref());
    let base = if let Some(sha) = input["mergeBase"].as_str() {
        repo.commit(sha)?
    } else if let Some(branch) = &name {
        let other = repo.commit(branch)?;
        repo.run(&["merge-base", &other, "HEAD"])?
    } else {
        "HEAD".to_owned()
    };
    Ok((name, base))
}

fn commits(repo: &Repo<'_>, input: &Value) -> Result<Value> {
    let (_, base) = base(repo, input)?;
    let log = repo.run(&[
        "log",
        "-n",
        "201",
        "--format=%H%x09%ci%x09%s",
        &format!("{base}..HEAD"),
        "--",
    ])?;
    let mut commits = Vec::new();
    for row in log.lines() {
        let mut fields = row.splitn(3, '\t');
        commits
            .push(json!({"sha":fields.next(),"committedAt":fields.next(),"subject":fields.next()}));
    }
    let truncated = commits.len() > 200;
    commits.truncate(200);
    Ok(json!({"commits":commits,"truncated":truncated}))
}

fn source(repo: &Repo<'_>, input: &Value, kind: &str) -> Result<Value> {
    let mut revisions = Vec::new();
    let mut base_ref = None;
    let mut head_ref = None;
    let mut merge_base = None;
    let mut subject = None;
    let title = match kind {
        "branch-range" => {
            let (name, base) = base(repo, input)?;
            base_ref = name;
            merge_base = Some(base.clone());
            head_ref = repo.head();
            revisions.push(base);
            "Changes"
        }
        "commit" => {
            let sha = repo.commit(required(input, "commitSha")?)?;
            base_ref = repo.commit(&format!("{sha}^")).ok();
            head_ref = Some(sha.clone());
            subject = Some(repo.run(&["log", "-1", "--format=%s", &sha])?);
            if let Some(parent) = &base_ref {
                revisions.push(parent.clone());
            }
            revisions.push(sha);
            "Commit"
        }
        "working-tree" => {
            if repo.commit("HEAD").is_ok() {
                base_ref = Some("HEAD".to_owned());
                revisions.push("HEAD".to_owned());
            } else {
                revisions.push("--cached".to_owned());
            }
            "Uncommitted"
        }
        _ => bail!("Invalid diff kind"),
    };
    let file = input["file"]["path"].as_str();
    let metadata = flag(input, "metadataOnly");
    let build = |format: &str| -> Result<Vec<u8>> {
        let mut args = if kind == "commit" && base_ref.is_none() {
            vec!["diff-tree", "--root", "-r", "--no-commit-id"]
        } else {
            vec!["diff"]
        };
        args.extend(["--no-ext-diff", "--no-textconv", "--no-renames", format]);
        if format != "-p" {
            args.push("-z");
        }
        if flag(input, "ignoreWhitespace") {
            args.push("-w");
        }
        args.extend(revisions.iter().map(String::as_str));
        args.push("--");
        if let Some(name) = file {
            files::relative(name)?;
            args.push(name);
        }
        repo.output(&args, &[], &[0])
    };
    let mut diff = if metadata { Vec::new() } else { build("-p")? };
    let status = String::from_utf8(build("--name-status")?)?;
    let mut kinds = HashMap::new();
    let mut names = status.split_terminator('\0');
    while let (Some(code), Some(path)) = (names.next(), names.next()) {
        kinds.insert(
            path,
            match code {
                "A" => "new",
                "D" => "deleted",
                _ => "change",
            },
        );
    }
    let mut stats = Vec::new();
    for (a, d, path) in numstat(&String::from_utf8(build("--numstat")?)?) {
        stats.push(json!({"path":path,"changeType":kinds.get(path.as_str()).unwrap_or(&"change"),"previousPath":null,"additions":a,"deletions":d}));
    }
    let mut truncated = diff.len() > DIFF_LIMIT;
    if kind != "commit" && !flag(input, "trackedOnly") {
        let untracked = repo.run(&["ls-files", "--others", "--exclude-standard", "-z"])?;
        for name in untracked.split_terminator('\0') {
            if file.is_some_and(|path| path != name) {
                continue;
            }
            if stats.len() >= 5000 || diff.len() > DIFF_LIMIT {
                truncated = true;
                break;
            }
            let path = repo.cwd.join(files::relative(name)?);
            let Ok(meta) = path.symlink_metadata() else {
                continue;
            };
            if !meta.is_file() || meta.len() > DIFF_LIMIT as u64 {
                truncated = true;
                continue;
            }
            let added = fs::read(&path)?;
            let lines = if added.contains(&0) {
                0
            } else {
                added.iter().filter(|b| **b == b'\n').count()
                    + usize::from(!added.is_empty() && !added.ends_with(b"\n"))
            };
            if !metadata {
                diff.extend(repo.output(
                    &[
                        "diff",
                        "--no-index",
                        "--no-ext-diff",
                        "--no-textconv",
                        "--",
                        "/dev/null",
                        name,
                    ],
                    &[],
                    &[0, 1],
                )?);
            }
            stats.push(json!({"path":name,"changeType":"new","previousPath":null,"additions":lines,"deletions":0}));
        }
    }
    truncated |= diff.len() > DIFF_LIMIT;
    diff.truncate(DIFF_LIMIT);
    let mut out = json!({"kind":kind,"id":kind,"title":title,"baseRef":base_ref,"headRef":head_ref,
        "diff":String::from_utf8_lossy(&diff),"diffHash":digest(if metadata{serde_json::to_vec(&stats)?}else{diff.clone()}),
        "truncated":truncated,"files":stats,"patchesDeferred":metadata});
    if let Some(base) = merge_base {
        out["mergeBase"] = json!(base);
    }
    if let Some(subject) = subject.filter(|s| !s.is_empty()) {
        out["commitSubject"] = json!(subject);
    }
    Ok(out)
}

pub(super) fn request(repo: &Repo<'_>, method: &str, input: &Value) -> Result<Value> {
    if method == "review.getBranchCommits" {
        return commits(repo, input);
    }
    if method == "review.getDiffFileContents" {
        return contents(repo, input);
    }
    let kind = input["file"]["sourceKind"]
        .as_str()
        .or_else(|| input["sourceKind"].as_str());
    let sources = if input["commitSha"].is_string() {
        vec![source(repo, input, "commit")?]
    } else if let Some(kind) = kind {
        vec![source(repo, input, kind)?]
    } else {
        let mut sources = vec![source(repo, input, "working-tree")?];
        if repo.commit("HEAD").is_ok() {
            sources.push(source(repo, input, "branch-range")?);
        }
        sources
    };
    let mut preview = json!({"cwd":repo.cwd,"generatedAt":now(),"sources":sources});
    // A cold T3 client treats a missing flag as a complete legacy response.
    // Only working-copy previews defer untracked files; commits never do.
    if flag(input, "trackedOnly") && !input["commitSha"].is_string() {
        preview["incomplete"] = json!(true);
    }
    Ok(preview)
}
