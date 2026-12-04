//! Adversarial checks against the production launcher. Only the local host
//! contributes evidence. Windows packaging supplies the helper beside the test.
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod unix {
    use athena_tooling::plugins::{
        policy::{ExecutionPolicy, PolicyVerification, ResourceLimits},
        process::{execute, execute_pinned},
        sha256,
    };
    use std::{fs, path::Path, time::Duration};
    use tokio_util::sync::CancellationToken;

    fn limits(millis: u64) -> ResourceLimits {
        ResourceLimits {
            timeout: Duration::from_millis(millis),
            max_stream_bytes: 512,
        }
    }

    #[tokio::test]
    async fn filesystem_escape_is_denied() {
        let root = tempfile::tempdir().unwrap();
        let work = root.path().join("work");
        fs::create_dir(&work).unwrap();
        #[cfg(target_os = "linux")]
        {
            // Independently exercise the required namespaces before testing the boundary.
            let probe = std::process::Command::new("/usr/bin/bwrap")
                .args([
                    "--unshare-user",
                    "--disable-userns",
                    "--unshare-pid",
                    "--ro-bind",
                    "/",
                    "/",
                    "--dev",
                    "/dev",
                    "--proc",
                    "/proc",
                    "--bind",
                ])
                .arg(&work)
                .arg(&work)
                .args(["--", "/bin/true"])
                .output();
            if !probe.as_ref().is_ok_and(|out| out.status.success()) {
                assert!(
                    std::env::var_os("ATHENA_REQUIRE_LIVE_SCIENCE").is_none(),
                    "The required Bubblewrap user and PID namespaces are unavailable: {probe:?}"
                );
                let out = execute(
                    "probe",
                    Path::new("/bin/true"),
                    &[],
                    &work,
                    limits(4000),
                    &CancellationToken::new(),
                )
                .await
                .unwrap();
                assert_eq!(out.receipt.exit_code, Some(0));
                assert_eq!(
                    out.receipt.isolation_verification,
                    PolicyVerification::UnverifiedByHostOS
                );
                eprintln!("Skipping the filesystem boundary check: bubblewrap is unavailable on this host.");
                return;
            }
        }
        fs::write(root.path().join("guard"), b"original").unwrap();
        std::os::unix::fs::symlink(root.path(), work.join("link")).unwrap();
        let output = execute("write", Path::new("/bin/sh"),
            &["-c", "echo ok > allowed && ! (echo forbidden > link/guard) && ! (echo forbidden > ../new)"],
            &work, limits(4000), &CancellationToken::new()).await.unwrap();
        assert_eq!(output.receipt.exit_code, Some(0));
        assert_eq!(
            output.receipt.isolation_verification,
            PolicyVerification::Verified
        );
        assert_eq!(fs::read(work.join("allowed")).unwrap(), b"ok\n");
        assert_eq!(fs::read(root.path().join("guard")).unwrap(), b"original");
        assert!(!root.path().join("new").exists());
        println!(
            "ENGINEERING_ISOLATION {}",
            serde_json::to_string(&output.receipt).unwrap()
        );
    }

    #[tokio::test]
    async fn credential_environment_is_scrubbed() {
        // Give only an isolated test host the canary, avoiding mutation of
        // the parallel harness environment or exposure of real credentials.
        const KEY: &str = "ATHENA_QA_CREDENTIAL";
        if std::env::var_os("ATHENA_QA_ENV_CHILD").is_none() {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "unix::credential_environment_is_scrubbed"])
                .env("ATHENA_QA_ENV_CHILD", "1")
                .env(KEY, "test-only-canary")
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }
        assert_eq!(std::env::var(KEY).unwrap(), "test-only-canary");
        let work = tempfile::tempdir().unwrap();
        let output = execute(
            "environment",
            Path::new("/usr/bin/env"),
            &[],
            work.path(),
            limits(4000),
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(output.receipt.exit_code, Some(0));
        let env = std::str::from_utf8(&output.stdout).unwrap();
        assert!(!env.contains(KEY) && !env.contains("test-only-canary"));
        assert!(env.lines().all(|entry| matches!(
            entry.split('=').next(),
            Some(
                "HOME"
                    | "TMPDIR"
                    | "PATH"
                    | "LC_ALL"
                    | "XDG_CACHE_HOME"
                    | "XDG_CONFIG_HOME"
                    | "XDG_DATA_HOME"
            )
        )));
        assert!(output.stderr.is_empty());
    }

    #[tokio::test]
    async fn surviving_grandchild_is_gone_after_timeout() {
        let work = tempfile::tempdir().unwrap();
        // The grandchild alone holds the lock. Close its pipes so EOF from the
        // launcher cannot be mistaken for proof of grandchild termination.
        let script = r#"
            /usr/bin/perl -MFcntl=:flock -e '
                open my $witness, ">", "live" or die "open live: $!";
                flock($witness, LOCK_EX) or die "flock live: $!";
                print "locked\n";
                close STDOUT or die "close stdout: $!";
                close STDERR or die "close stderr: $!";
                sleep 60;
            ' &
            wait
        "#;
        let run = execute(
            "tree",
            Path::new("/bin/sh"),
            &["-c", script],
            work.path(),
            limits(3000),
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(
            run.stdout,
            b"locked\n",
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        assert!(run.receipt.timed_out && !run.receipt.cancelled && run.receipt.streams_complete);
        assert!(
            run.receipt.duration_ms < 10000,
            "launcher did not return promptly"
        );
        let witness = fs::File::open(work.path().join("live")).unwrap();
        // SIGKILL delivery to siblings of the reaped child is asynchronous.
        tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                match witness.try_lock() {
                    Ok(()) => break,
                    Err(fs::TryLockError::WouldBlock) => {
                        tokio::time::sleep(Duration::from_millis(10)).await
                    }
                    Err(fs::TryLockError::Error(err)) => {
                        panic!("cannot inspect grandchild lock: {err}")
                    }
                }
            }
        })
        .await
        .expect("grandchild retained its lock after timeout");
    }

    #[tokio::test]
    async fn cancellation_after_start_returns_cancelled_receipt() {
        let work = tempfile::tempdir().unwrap();
        let token = CancellationToken::new();
        let run = execute(
            "cancel",
            Path::new("/bin/sh"),
            &["-c", "printf started; touch ready; exec sleep 60"],
            work.path(),
            limits(8000),
            &token,
        );
        let signal = async {
            tokio::time::timeout(Duration::from_secs(4), async {
                while !work.path().join("ready").exists() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            token.cancel();
        };
        let (result, ()) = tokio::join!(run, signal);
        let out = result.unwrap();
        assert!(out.receipt.cancelled && !out.receipt.timed_out && out.receipt.streams_complete);
        assert_eq!(out.stdout, b"started");
        assert!(out.receipt.duration_ms < 8000);
    }

    #[tokio::test]
    async fn timeout_preserves_bounded_independent_stream_digests() {
        let work = tempfile::tempdir().unwrap();
        let cancel = CancellationToken::new();
        let limits = ResourceLimits {
            max_stream_bytes: 4,
            ..limits(700)
        };
        let out = execute(
            "timeout",
            Path::new("/bin/sh"),
            &["-c", "printf '1234'; printf '4321' >&2; exec sleep 60"],
            work.path(),
            limits,
            &cancel,
        )
        .await
        .unwrap();
        let receipt = out.receipt;
        assert!(receipt.timed_out && !receipt.cancelled && receipt.streams_complete);
        assert!((700..6000).contains(&receipt.duration_ms));
        assert_eq!((receipt.stdout_bytes, receipt.stderr_bytes), (4, 4));
        assert_eq!(receipt.stdout_sha256, sha256(b"1234"));
        assert_eq!(receipt.stderr_sha256, sha256(b"4321"));
        for script in ["printf 12345", "printf 12345 >&2"] {
            assert_eq!(
                execute(
                    "cap",
                    Path::new("/bin/sh"),
                    &["-c", script],
                    work.path(),
                    limits,
                    &cancel
                )
                .await
                .unwrap_err()
                .code,
                "tool_output_limit"
            );
        }
    }

    #[tokio::test]
    async fn changed_policy_pin_and_unbounded_limits_rejected_before_spawn() {
        let work = tempfile::tempdir().unwrap();
        let mut policy = ExecutionPolicy::for_native_host(limits(3000));
        let pin = policy.hash();
        policy.limits.max_stream_bytes += 1;
        let cancel = CancellationToken::new();
        for (expected, code) in [
            (pin, "engineering_policy_changed"),
            (String::new(), "engineering_invalid_request"),
        ] {
            if expected.is_empty() {
                policy.limits.max_stream_bytes = usize::MAX;
            }
            let err = execute_pinned(
                "reject",
                Path::new("/usr/bin/touch"),
                &["ran"],
                work.path(),
                &policy,
                &expected,
                &cancel,
            )
            .await
            .unwrap_err();
            assert_eq!(err.code, code);
            assert!(!work.path().join("ran").exists());
        }
    }
}
