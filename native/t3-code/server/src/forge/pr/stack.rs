use super::*;

fn decode(data: &Value) -> Result<Value> {
    let number = positive(&data["number"])?;
    let id = identifier(&data["id"])
        .or_else(|| identifier(&data["node_id"]))
        .unwrap_or_else(|| number.to_string());
    let mut layers = vec![];
    for item in list(data, "pull_requests") {
        let mut layer = json!({"number":positive(&item["number"])?,"headBranch":required(&item["head"],"ref")?,"state":state(item)});
        if let Some(sha) = first(&item["head"], &["sha"]) {
            layer["headSha"] = json!(safe_sha(sha)?);
        }
        if let Some(draft) = item["draft"].as_bool() {
            layer["isDraft"] = json!(draft);
        }
        if let Some(title) = first(item, &["title"]) {
            layer["title"] = json!(title);
        }
        layers.push(layer);
    }
    let base = data["base"]
        .as_str()
        .or_else(|| first(&data["base"], &["ref"]))
        .context("Stack base missing")?;
    Ok(
        json!({"id":id,"number":number,"url":first(data,&["html_url","url"]).context("Stack URL missing")?,"base":base,"layers":layers}),
    )
}
pub(super) fn load(route: &Route, n: u64) -> Result<Value> {
    if !route.is("github") {
        return Ok(Value::Null);
    }
    let api = &route.api;
    let result = api.repo(&format!("stacks?pull_request={n}"))?;
    let Some(row) = arr(&result).first() else {
        return Ok(Value::Null);
    };
    let number = positive(&row["number"])?;
    let entry = api
        .repo(&format!("stacks/{number}"))
        .unwrap_or_else(|_| row.clone());
    let result = decode(&entry)?;
    ensure!(
        result["number"] == number && list(&result, "layers").iter().any(|l| l["number"] == n),
        "The pull request moved to another stack"
    );
    Ok(result)
}

fn validate<'a>(data: &'a Value, input: &Value, n: u64) -> Result<Vec<&'a Value>> {
    ensure!(
        data["number"] == input["stackNumber"] && data["number"].is_number(),
        "The pull request stack changed"
    );
    let layers = list(data, "layers");
    let last = layers
        .iter()
        .position(|l| l["number"] == n)
        .context("Pull request is no longer a stack member")?;
    if input["action"] == "update-branch" {
        ensure!(
            last + 1 == layers.len(),
            "Update the stack from its top layer"
        );
    }
    let pending = layers[..=last]
        .iter()
        .filter(|v| v["state"] != "merged")
        .collect::<Vec<_>>();
    let expected = list(input, "expectedStackHeads");
    ensure!(
        !pending.is_empty()
            && pending.len() == expected.len()
            && layers[last]["state"] == "open"
            && pending.iter().all(|v| v["state"] == "open"
                && v["headSha"].is_string()
                && expected
                    .iter()
                    .any(|e| e["number"] == v["number"] && e["headSha"] == v["headSha"])),
        "Stack heads changed. Refresh and review each affected layer."
    );
    Ok(pending)
}

pub(super) fn run(route: &Route, n: u64, input: &Value, method: &str) -> Result<()> {
    let data = load(route, n)?;
    let layers = validate(&data, input, n)?;
    let head = required(layers.last().unwrap(), "headSha")?;
    changed_head(input, head)?;
    let api = &route.api;
    match s(input, "action") {
        "update-branch" => rebase(route, &data, &layers),
        "merge" => {
            let mut response = api.change(
                "PUT",
                &format!("pulls/{n}/merge-async"),
                &json!({"merge_method":method,"merge_action":"default","sha":head}),
            )?;
            let start = std::time::Instant::now();
            let mut delay = 1;
            while response["status"] == "pending" && start.elapsed().as_secs() < 300 {
                let key = escape(required(&response["details"], "uuid")?);
                std::thread::sleep(Duration::from_secs(delay));
                delay = (delay * 2).min(10);
                response = api.repo(&format!("pulls/{n}/merge-async/{key}"))?;
            }
            ensure!(
                matches!(s(&response, "status"), "merged" | "enqueued"),
                "Stack merge did not finish. Refresh its state before retrying."
            );
            Ok(())
        }
        "enable-auto-merge" | "disable-auto-merge" => {
            let data = api.document("PullRequestNodeId", json!({"number":n}))?;
            let id = required(&data["repository"]["pullRequest"], "id")?;
            if input["action"] == "enable-auto-merge" {
                api.document("EnablePullRequestAutoMerge",json!({"input":{"pullRequestId":id,"mergeMethod":method.to_uppercase(),"expectedHeadOid":head,"includeStack":true}}))?;
            } else {
                api.document("DisableStackAutoMerge", json!({"pullRequestId":id}))?;
            }
            Ok(())
        }
        _ => bail!("Unsupported stack action"),
    }
}

/// Work on detached refs in a disposable repository. An atomic push with
/// individual leases fails closed if any layer moved during the rebase.
fn rebase(route: &Route, stack: &Value, layers: &[&Value]) -> Result<()> {
    let remote = &route.api.remote;
    let base = required(stack, "base")?;
    let mut branches = vec![base.to_owned()];
    for layer in layers {
        let info = route
            .api
            .repo(&format!("pulls/{}", positive(&layer["number"])?))?;
        ensure!(
            s(&info["head"]["repo"], "full_name").eq_ignore_ascii_case(&remote.repo)
                && info["head"]["sha"] == layer["headSha"],
            "A stack layer changed or belongs to a different repository"
        );
        let branch = required(layer, "headBranch")?;
        ensure!(
            info["head"]["ref"] == branch && !branches.iter().any(|v| v == branch),
            "Unexpected stack branch"
        );
        branches.push(branch.to_owned());
    }
    let dir = tempfile::tempdir()?;
    let no_hooks = format!(
        "core.hooksPath={}",
        dir.path().join(".git").join("unused-hooks").display()
    );
    let git = |args: &[&str]| -> Result<String> {
        let bytes = process::output(
            Command::new("git")
                .current_dir(dir.path())
                .args([
                    "-c",
                    &no_hooks,
                    "-c",
                    "commit.gpgSign=false",
                    "-c",
                    "submodule.recurse=false",
                    "-c",
                    "rebase.autoStash=false",
                    "-c",
                    "user.name=T3 Code",
                    "-c",
                    "user.email=t3-code@localhost",
                ])
                .args(args)
                .env("GIT_TERMINAL_PROMPT", "0")
                .env("GIT_EDITOR", "true")
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .env_remove("GIT_INDEX_FILE")
                .env_remove("GIT_COMMON_DIR"),
            &[],
            &[0],
            180,
            1024 * 1024,
            "Stack rebase",
        )?;
        Ok(String::from_utf8(bytes)?.trim().into())
    };
    git(&["init", "--quiet"])?;
    git(&[
        "remote",
        "add",
        "origin",
        &format!("https://{}/{}.git", remote.host, remote.repo),
    ])?;
    let mut args = vec!["push".to_owned(), "--atomic".into()];
    let mut refs = vec![];
    for (i, branch) in branches.iter().enumerate() {
        ensure!(!branch.starts_with('-'), "Invalid branch");
        let full = format!("refs/heads/{branch}");
        git(&["check-ref-format", &full])?;
        let local = format!("refs/t3/input/{i}");
        git(&[
            "fetch",
            "--quiet",
            "--no-tags",
            "origin",
            &format!("{full}:{local}"),
        ])?;
        let sha = git(&["rev-parse", "--verify", &local])?;
        if i > 0 {
            ensure!(
                sha == layers[i - 1]["headSha"],
                "A stack branch changed since review"
            );
            args.push(format!("--force-with-lease={full}:{sha}"));
        }
        refs.push(sha);
    }
    let mut parent = refs[0].clone();
    let mut proposed = vec![];
    for i in 1..branches.len() {
        let upstream = if i == 1 {
            let previous = list(stack, "layers")
                .iter()
                .take_while(|v| v["number"] != layers[0]["number"])
                .last();
            if let Some(sha) = previous.and_then(|v| first(v, &["headSha"])) {
                git(&["merge-base", sha, &refs[i]])?
            } else {
                git(&["merge-base", &parent, &refs[i]])?
            }
        } else {
            refs[i - 1].clone()
        };
        git(&["rebase", "--onto", &parent, &upstream, &refs[i]])
            .context("Stack rebase stopped before publishing any changes")?;
        parent = git(&["rev-parse", "--verify", "HEAD"])?;
        proposed.push(format!("{parent}:refs/heads/{}", branches[i]));
    }
    args.push("origin".into());
    args.extend(proposed);
    git(&args.iter().map(String::as_str).collect::<Vec<_>>())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stack_heads_are_exact_and_complete() {
        let rows = json!([{"number":2,"state":"open","headSha":"x"},{"number":3,"state":"open","headSha":"y"}]);
        let stack = json!({"number":9,"layers":rows});
        let mut input = json!({"action":"merge","stackNumber":9,"expectedStackHeads":rows});
        assert_eq!(validate(&stack, &input, 3).unwrap().len(), 2);
        input["expectedStackHeads"][0]["headSha"] = json!("z");
        assert!(validate(&stack, &input, 3).is_err());
        input["expectedStackHeads"][0] = rows[1].clone();
        assert!(validate(&stack, &input, 3).is_err());
    }
}
