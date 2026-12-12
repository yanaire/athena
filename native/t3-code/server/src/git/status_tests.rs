//! Exercise the same workspace folder selector and cwd-based reads as the
//! desktop Git panel. The server never chooses or persists a checkout for it.
use super::*;
use crate::{Options, Workspace, auth, server};
use std::fs;

const NAME: &str = "status panel.txt";

fn seed(path: &Path, branch: &str) -> Result<()> {
    fs::create_dir_all(path)?;
    let repo = Repo::new(path);
    repo.run(&["init", "-q", "-b", branch])?;
    repo.run(&["config", "core.hooksPath", ".git/unused-hooks"])?;
    repo.run(&["config", "commit.gpgSign", "false"])?;
    fs::write(path.join(NAME), "original\n")?;
    repo.run(&["add", "--", NAME])?;
    repo.run(&[
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.invalid",
        "commit",
        "-q",
        "-m",
        "fixture",
    ])?;
    Ok(())
}

#[tokio::test]
async fn selected_repository_refresh_keeps_staged_paths_with_zero_net_diff() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?.join("project");
    let api = root.join("api");
    let web = root.join("packages/web");
    seed(&api, "api-main")?;
    seed(&web, "web-main")?;
    let ui = Workspace(server::open_control(
        Options::new(root.clone(), tmp.path().join("profile")),
        String::new(),
        &auth::secret(),
        0,
        Default::default(),
    )?);
    let project = ui.initial()["bootstrapProjectId"].clone();
    let folders = || ui.call("workspace.listFolders", json!({"projectId":project}));
    let available = folders().await?;
    let entries = available["folders"].as_array().context("missing folders")?;
    assert_eq!(entries.len(), 2);
    for cwd in [&api, &web] {
        assert!(
            entries
                .iter()
                .any(|f| f["path"] == json!(cwd) && f["state"] == "git")
        );
    }
    let refresh = |cwd: &Path| ui.call("vcs.refreshStatus", json!({"cwd":cwd, "localOnly":true}));
    assert_eq!(refresh(&root).await?["isRepo"], false);
    let clean = refresh(&api).await?;
    assert_eq!(clean["refName"], "api-main");
    assert_eq!(clean["hasWorkingTreeChanges"], false);
    assert_eq!(refresh(&web).await?["hasWorkingTreeChanges"], false);

    // The working tree matches HEAD but not the index. Git status reports
    // both edits and T3 shows the path once with zero net additions/deletions.
    let repo = Repo::new(&web);
    fs::write(web.join(NAME), "staged but not committed\n")?;
    repo.run(&["add", "--", NAME])?;
    fs::write(web.join(NAME), "original\n")?;
    let index = repo.run(&["ls-files", "--stage"])?;
    assert_eq!(
        repo.run(&["status", "--porcelain=v1", "-z"])?,
        format!("MM {NAME}\0")
    );
    assert_eq!(repo.run(&["show", &format!("HEAD:{NAME}")])?, "original");
    let selected = refresh(&web).await?;
    assert_eq!(selected["workingTree"]["rootPath"], json!(web));
    assert_eq!(selected["refName"], "web-main");
    assert_eq!(selected["hasWorkingTreeChanges"], true);
    assert_eq!(
        selected["workingTree"]["files"],
        json!([{"path":NAME, "insertions":0,"deletions":0}])
    );
    assert_eq!(selected["workingTree"]["fileCount"], 1);
    assert_eq!(refresh(&api).await?, clean);
    assert_eq!(folders().await?, available);
    assert_eq!(refresh(&web).await?, selected);
    let snapshot = ui.call("subscribeVcsStatus", json!({"cwd":web})).await?;
    assert_eq!(snapshot["local"]["workingTree"], selected["workingTree"]);
    let brief = ui
        .call(
            "subscribeVcsStatus",
            json!({"cwd":web,"omitWorkingTreeFiles":true}),
        )
        .await?;
    assert_eq!(brief["local"]["hasWorkingTreeChanges"], true);
    assert_eq!(brief["local"]["workingTree"]["fileCount"], 1);
    assert_eq!(brief["local"]["workingTree"]["files"], json!([]));
    assert_eq!(repo.run(&["ls-files", "--stage"])?, index);

    // Retain ordinary net counts without adding the staged edit a second time.
    fs::write(web.join(NAME), "original\nnew edit\n")?;
    let changed = refresh(&web).await?;
    assert_eq!(
        changed["workingTree"]["files"],
        json!([{"path":NAME,"insertions":1,"deletions":0}])
    );
    assert_eq!(refresh(&api).await?, clean);
    Ok(())
}

#[tokio::test]
async fn tracked_review_preview_signals_the_follow_up_for_untracked_files() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?.join("project");
    seed(&root, "main")?;
    let repo = Repo::new(&root);
    let ui = Workspace(server::open_control(
        Options::new(root.clone(), tmp.path().join("profile")),
        String::new(),
        &auth::secret(),
        0,
        Default::default(),
    )?);
    let read = |input| ui.call("review.getDiffPreview", input);
    let index = repo.run(&["ls-files", "--stage"])?;
    fs::write(root.join(NAME), "tracked edit\n")?;
    let tracked_only = json!({"cwd":root,"sourceKind":"working-tree","trackedOnly":true});
    let early = read(tracked_only).await?;
    fs::create_dir_all(root.join(".git/info"))?;
    fs::write(root.join(".git/info/exclude"), "excluded.txt\n")?;
    fs::write(root.join("excluded.txt"), "ignored\n")?;
    fs::write(root.join("new file.txt"), "new text\n")?;

    for kind in ["working-tree", "branch-range"] {
        for metadata in [true, false] {
            let full_input = json!({"cwd":root,"sourceKind":kind,"metadataOnly":metadata,"includeFileFingerprints":true});
            let mut first_input = full_input.clone();
            first_input["trackedOnly"] = json!(true);
            let first = read(first_input).await?;
            let full = read(full_input).await?;
            let from = &first["sources"][0];
            let to = &full["sources"][0];
            assert_eq!(from["files"].as_array().unwrap().len(), 1);
            assert_eq!(from["files"][0]["path"], NAME);
            assert_eq!(to["files"].as_array().unwrap().len(), 2);
            assert_eq!(to["files"][0], from["files"][0]);
            assert_eq!(to["files"][1]["path"], "new file.txt");
            assert_eq!(from["truncated"], false);
            assert_eq!(to["truncated"], false);
            assert_eq!(from["patchesDeferred"], metadata);
            assert!(!from["diff"].as_str().unwrap().contains("new text"));
            assert_eq!(
                to["diff"].as_str().unwrap().contains("+new text"),
                !metadata
            );
            assert!(!to["diff"].as_str().unwrap().contains("ignored"));
            assert!(full.get("incomplete").is_none());
            assert_eq!(first["incomplete"], true);
        }
    }
    // A tracked-only read has not checked for new files, even if none existed.
    assert_eq!(early["incomplete"], true);
    let commit = read(json!({"cwd":root,"commitSha":"HEAD","trackedOnly":true})).await?;
    assert!(commit.get("incomplete").is_none());
    assert_eq!(index, repo.run(&["ls-files", "--stage"])?);
    Ok(())
}
