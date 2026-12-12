//! Exercise the real CLI and its private host connection, never a machine
//! policy path, existing project or user profile.
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};
use tempfile::TempDir;

struct Sandbox {
    dir: TempDir,
    profile: PathBuf,
    policy: PathBuf,
}

impl Sandbox {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path().join("data");
        let policy = dir.path().join("machine policy.json");
        Self {
            dir,
            profile,
            policy,
        }
    }

    fn command(&self, exe: &str) -> Command {
        let mut cmd = Command::new(exe);
        cmd.current_dir(self.dir.path())
            .arg("--base-dir")
            .arg(&self.profile)
            .env("T3CODE_DEV_MANAGED_POLICY_PATH", &self.policy)
            .env("HOME", self.dir.path())
            .env("USERPROFILE", self.dir.path())
            .env("PATH", self.dir.path().join("empty-bin"))
            .env_remove("T3CODE_RELAY_URL")
            .env_remove("T3CODE_CLERK_PUBLISHABLE_KEY");
        cmd
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(env!("CARGO_BIN_EXE_t3"))
            .args(args)
            .output()
            .unwrap()
    }

    fn report(&self, args: &[&str]) -> Value {
        let output = self
            .command(env!("CARGO_BIN_EXE_t3"))
            .arg("--json")
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "CLI returned {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }

    fn write(&self, name: &str, value: &Value) {
        fs::write(self.dir.path().join(name), value.to_string()).unwrap();
    }
}

fn example() -> Value {
    json!({"schemaVersion":1,"organization":"R&D <연구실>",
        "settings":{"defaultRuntimeMode":{"locked":true,"value":"approval-required"}},
        "limits":{"clients":["desktop","local-browser"],"telemetry":false,
            "updates":{"mode":"auto","feedUrl":"https://example.invalid/PRIVATE-FEED"}}})
}

#[test]
fn drafts_and_settings_work_even_with_a_broken_install_and_do_not_create_a_profile() {
    let sandbox = Sandbox::new();
    fs::write(&sandbox.policy, b"{").unwrap();
    sandbox.write("draft.json", &example());
    let report = sandbox.report(&["policy", "check", "draft.json"]);
    assert_eq!(report["managedPolicy"]["organization"], "R&D <연구실>");
    assert_eq!(
        report["managedPolicy"]["fingerprint"]
            .as_str()
            .unwrap()
            .len(),
        12
    );
    assert_eq!(
        report["summary"]["lockedSettings"],
        json!(["defaultRuntimeMode"])
    );
    assert_eq!(report["summary"]["limits"]["connect"], false);
    assert!(!report.to_string().contains("PRIVATE-FEED"));
    let output = sandbox.run(&["policy", "check", "draft.json"]);
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("approval-required") && text.contains("(locked)"));
    assert!(!text.contains("PRIVATE-FEED"));
    let settings = sandbox.report(&["policy", "settings"]);
    let contract: Value = serde_json::from_str(include_str!("../contracts/policy.json")).unwrap();
    for (key, value) in contract["defaults"].as_object().unwrap() {
        assert_eq!(settings.get(key), Some(value));
    }
    assert_eq!(settings.as_object().unwrap().len(), 114);
    assert_eq!(settings["idleCompaction"], "(no default)");
    assert!(settings["defaultModelSelection"].is_null());
    let output = sandbox.run(&["policy", "settings"]);
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(
        text.lines()
            .any(|line| line == "idleCompaction = (no default)")
    );
    let missing = sandbox.run(&["policy", "check", "missing.json"]);
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("No policy file"));
    assert!(!sandbox.profile.exists());
}

#[test]
fn writes_only_templates_and_rejects_a_null_setting_before_export() {
    let sandbox = Sandbox::new();
    let mut draft = example();
    sandbox.write("draft.json", &draft);
    let files = sandbox.report(&["policy", "templates", "out", "--policy", "draft.json"]);
    assert_eq!(files["files"].as_array().unwrap().len(), 3);
    let output = sandbox.dir.path().join("out");
    for (relative, source) in [
        (
            "windows/t3code.admx",
            include_str!("../contracts/t3code.admx"),
        ),
        (
            "windows/en-US/t3code.adml",
            include_str!("../contracts/t3code.adml"),
        ),
    ] {
        assert_eq!(fs::read_to_string(output.join(relative)).unwrap(), source);
    }
    let mobileconfig =
        |root: &Path| fs::read_to_string(root.join("macos/t3code.mobileconfig")).unwrap();
    let content = mobileconfig(&output);
    assert!(content.contains("R&amp;D &lt;연구실&gt;"));
    assert!(content.contains("com.t3tools.t3code"));
    assert!(content.contains("PRIVATE-FEED"));
    sandbox.report(&["policy", "templates", "out"]);
    let sample = mobileconfig(&output);
    assert!(sample.contains("Example Corp"));
    assert!(!sample.contains("PRIVATE-FEED"));
    draft["settings"]["defaultModelSelection"] = json!({"value":null,"locked":true});
    sandbox.write("null.json", &draft);
    let result = sandbox.run(&["policy", "templates", "bad", "--policy", "null.json"]);
    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("settings.defaultModelSelection is null")
    );
    assert!(!sandbox.dir.path().join("bad").exists());
    assert!(!sandbox.run(&["policy", "templates", " "]).status.success());
    assert!(!sandbox.profile.exists());
}

#[cfg(all(debug_assertions, t3_dev_policy))]
mod development {
    use super::*;
    use std::{
        io::Read,
        process::{Child, Stdio},
        time::{Duration, Instant},
    };
    use wait_timeout::ChildExt;

    struct Host(Child);
    impl Drop for Host {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn absent_is_unmanaged_but_invalid_startup_fails_before_profile_creation() {
        let sandbox = Sandbox::new();
        let unmanaged = sandbox.report(&["policy", "show"]);
        assert!(unmanaged["managedPolicy"].is_null());
        assert!(unmanaged["runningServer"].is_null());
        let mut typo = example();
        typo["limits"]["unknownRestriction"] = json!(false);
        fs::write(&sandbox.policy, typo.to_string()).unwrap();
        let show = sandbox.run(&["policy", "show"]);
        assert_eq!(show.status.code(), Some(77));
        assert!(!String::from_utf8_lossy(&show.stderr).contains("PRIVATE-FEED"));
        assert!(
            !sandbox
                .run(&["policy", "check", "machine policy.json"])
                .status
                .success()
        );
        for mut cmd in [sandbox.command(env!("CARGO_BIN_EXE_t3-server")), {
            let mut cmd = sandbox.command(env!("CARGO_BIN_EXE_t3"));
            cmd.arg("serve");
            cmd
        }] {
            let mut child = Host(
                cmd.stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .unwrap(),
            );
            let status = child
                .0
                .wait_timeout(Duration::from_secs(10))
                .unwrap()
                .expect("invalid policy started a host");
            assert_eq!(status.code(), Some(77));
            assert!(!sandbox.profile.exists());
        }
    }

    #[test]
    fn refuses_unavailable_clients_before_opening_a_profile_or_prompting_for_login() {
        let sandbox = Sandbox::new();
        let project = sandbox.dir.path().join("workspace");
        fs::create_dir(&project).unwrap();
        let install = |kind| {
            fs::write(
                &sandbox.policy,
                json!({"schemaVersion":1,
            "organization":"Access Test Lab","limits":{"clients":[kind]}})
                .to_string(),
            )
            .unwrap()
        };
        let denied = |args: &[&str]| {
            let mut child = Host(
                sandbox
                    .command(env!("CARGO_BIN_EXE_t3"))
                    .arg("--json")
                    .args(args)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped())
                    .spawn()
                    .unwrap(),
            );
            let status = child
                .0
                .wait_timeout(Duration::from_secs(10))
                .unwrap()
                .expect("blocked command started a host");
            let mut error = String::new();
            child
                .0
                .stderr
                .take()
                .unwrap()
                .read_to_string(&mut error)
                .unwrap();
            assert_eq!(status.code(), Some(1), "{args:?}");
            assert!(error.contains("Access Test Lab"), "{args:?} ignored policy");
            assert!(!sandbox.profile.exists(), "{args:?} created a profile");
        };
        install("local-browser");
        denied(&["app", "workspace"]);
        install("desktop");
        denied(&["serve", "workspace"]);
        denied(&["serve", "workspace", "--host", "203.0.113.1"]);
        denied(&["pair", "--tailscale"]);
        denied(&["pair", "--local"]);
        denied(&["connect", "link"]);
        denied(&["connect", "check"]);
        // A user can still see why T3 Connect is unavailable.
        let status = sandbox.report(&["connect", "status"]);
        assert_eq!(status["linked"], false);
        assert_eq!(status["linkableHere"], false);
    }

    #[test]
    fn installed_policy_tracks_content_not_path_or_whitespace() {
        let sandbox = Sandbox::new();
        let policy = example();
        fs::write(&sandbox.policy, policy.to_string()).unwrap();
        let shown = sandbox.report(&["policy", "show"]);
        assert!(shown["runningServer"].is_null());
        assert!(!shown.to_string().contains("PRIVATE-FEED"));
        fs::write(
            &sandbox.policy,
            serde_json::to_string_pretty(&policy).unwrap(),
        )
        .unwrap();
        assert_eq!(sandbox.report(&["policy", "show"]), shown);
        sandbox.write("draft.json", &policy);
        let checked = sandbox.report(&["policy", "check", "draft.json"]);
        assert_eq!(
            checked["managedPolicy"]["fingerprint"],
            shown["managedPolicy"]["fingerprint"]
        );
        let mut changed = policy;
        changed["limits"]["updates"]["feedUrl"] = json!("https://other.example.invalid");
        fs::write(&sandbox.policy, changed.to_string()).unwrap();
        let changed = sandbox.report(&["policy", "show"]);
        assert_eq!(changed["summary"], shown["summary"]);
        assert_ne!(
            changed["managedPolicy"]["fingerprint"],
            shown["managedPolicy"]["fingerprint"]
        );
        assert!(!sandbox.profile.exists());
    }

    #[test]
    fn live_host_fingerprint_tracks_the_loaded_policy_until_restart() {
        let sandbox = Sandbox::new();
        let project = sandbox.dir.path().join("workspace");
        fs::create_dir(&project).unwrap();
        fs::write(&sandbox.policy, example().to_string()).unwrap();
        let mut host = Host(
            sandbox
                .command(env!("CARGO_BIN_EXE_t3-server"))
                .arg(&project)
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let deadline = Instant::now() + Duration::from_secs(15);
        let loaded = loop {
            if let Some(code) = host.0.try_wait().unwrap() {
                let mut diagnostic = String::new();
                host.0
                    .stderr
                    .take()
                    .unwrap()
                    .read_to_string(&mut diagnostic)
                    .unwrap();
                panic!(
                    "test server stopped ({code}) before the private socket was ready: {diagnostic}"
                );
            }
            assert!(
                Instant::now() < deadline,
                "missing live policy on local socket"
            );
            if sandbox.profile.join("local-control.json").exists() {
                let report = sandbox.report(&["policy", "show"]);
                if report["runningServer"]["matches"] == true {
                    break report;
                }
            }
            std::thread::sleep(Duration::from_millis(30));
        };
        assert_eq!(loaded["runningServer"]["pid"], host.0.id());
        assert_eq!(loaded["managedPolicy"], loaded["runningServer"]["loaded"]);
        assert!(!loaded.to_string().contains("PRIVATE-FEED"));
        fs::write(
            &sandbox.policy,
            serde_json::to_string_pretty(&example()).unwrap(),
        )
        .unwrap();
        assert_eq!(
            sandbox.report(&["policy", "show"])["runningServer"]["matches"],
            true
        );
        let mut changed = example();
        changed["limits"]["telemetry"] = json!(true);
        fs::write(&sandbox.policy, changed.to_string()).unwrap();
        let stale = sandbox.report(&["policy", "show"]);
        assert_eq!(stale["runningServer"]["matches"], false);
        assert_eq!(stale["runningServer"]["loaded"], loaded["managedPolicy"]);
        fs::remove_file(&sandbox.policy).unwrap();
        let pending = sandbox.report(&["policy", "show"]);
        assert!(pending["managedPolicy"].is_null());
        assert_eq!(pending["runningServer"]["matches"], false);
        let message = sandbox.run(&["policy", "show"]);
        assert!(String::from_utf8_lossy(&message.stdout).contains("Restart T3 Code"));
    }
}
