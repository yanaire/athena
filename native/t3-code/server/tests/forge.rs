//! Repository and review tests use temporary Git remotes only.
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command, time::Duration};
use t3_server::{NativeHost, Options, Workspace};
use uuid::Uuid;

fn git(cwd: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(cwd)
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgSign=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().into()
}

async fn phase(api: &Workspace, key: &str) -> Value {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let items = api.call("subscribeProjectClones", json!({})).await.unwrap();
            let row = items
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["projectId"] == key)
                .unwrap();
            if row["phase"] != "running" {
                break row.clone();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap()
}
fn initialize(path: &Path) {
    git(path, &["init", "-b", "main"]);
    fs::write(path.join("readme.md"), "로컬 저장소").unwrap();
    git(path, &["add", "readme.md"]);
    git(path, &["commit", "-m", "initial"]);
}

#[tokio::test]
async fn clone_retries_use_a_clean_destination_and_never_replace_user_files() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let source = root.join("source");
    fs::create_dir_all(&source).unwrap();
    let dest = root.join("checkout");
    let host = NativeHost::start(Options::new(root.clone(), temp.path().join("profile")))
        .await
        .unwrap();
    let api = host.workspace();
    let key = Uuid::new_v4().to_string();
    let input = json!({"projectId":key,"title":"Local clone","createdAt":"2026-03-12T00:00:00.000Z",
        "remoteUrl":source,"destinationPath":dest});
    let result = api.call("projectClone.start", input.clone()).await.unwrap();
    assert_eq!(result["projectId"], key);
    let failed = phase(&api, &key).await;
    assert_eq!(failed["phase"], "failed");
    assert!(!dest.exists());
    initialize(&source);
    fs::create_dir(&dest).unwrap();
    fs::write(dest.join("mine"), "protected").unwrap();
    assert!(
        api.call("projectClone.retry", json!({"projectId":key}))
            .await
            .is_err()
    );
    assert_eq!(fs::read_to_string(dest.join("mine")).unwrap(), "protected");
    fs::remove_file(dest.join("mine")).unwrap();
    assert_eq!(
        api.call("projectClone.retry", json!({"projectId":key}))
            .await
            .unwrap()["applied"],
        true
    );
    let done = phase(&api, &key).await;
    assert_eq!(done["phase"], "done", "{done}");
    assert_eq!(done["percent"], 100);
    assert!(done["sequence"].as_i64() > failed["sequence"].as_i64());
    assert_eq!(
        git(&dest, &["rev-parse", "HEAD"]),
        git(&source, &["rev-parse", "HEAD"])
    );
    assert!(
        !fs::read_dir(&root)
            .unwrap()
            .flatten()
            .any(|p| p.file_name().to_string_lossy().starts_with(".t3-clone-"))
    );
    let shell = api
        .call("orchestration.subscribeShell", json!({}))
        .await
        .unwrap();
    assert!(
        shell["snapshot"]["projects"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["id"] == key)
    );
    for remote in [
        "https://foo:secret@github.com/name/project",
        "ssh://git@-invalid/path/repo",
        "ext::invalid",
        "https://github.com/name/repo?token=invalid",
        "git@-invalid:org/project",
    ] {
        let rejected = api
            .call(
                "sourceControl.cloneRepository",
                json!({"remoteUrl":remote,"destinationPath":root.join("bad")}),
            )
            .await;
        assert!(rejected.is_err());
        assert!(!root.join("bad").exists());
    }
    assert!(
        api.call(
            "sourceControl.cloneRepository",
            json!({"remoteUrl":source,"destinationPath":temp.path().join("outside")})
        )
        .await
        .is_err()
    );
    host.stop().await.unwrap();
}
