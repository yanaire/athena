use athena_tooling::plugins::{
    discovery::{discover, Availability},
    matrix::support_matrix,
    policy::{Platform, PolicyVerification},
};
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn matrix_covers_all_families_and_separates_target_declarations_from_host_evidence() {
    let root = tempfile::tempdir().unwrap();
    let cancel = CancellationToken::new();
    let matrix = support_matrix(root.path(), &cancel).await.unwrap();
    assert_eq!(matrix.host, Platform::host());
    assert_eq!(matrix.architecture, std::env::consts::ARCH);
    assert_eq!(matrix.platforms.len(), 3);
    for target in &matrix.platforms {
        assert_eq!(
            target.verification,
            if target.platform == matrix.host {
                PolicyVerification::Declared
            } else {
                PolicyVerification::UnverifiedByHostOS
            }
        );
    }
    assert_eq!(
        matrix.tools.keys().copied().collect::<Vec<_>>(),
        [
            "CadQuery",
            "FreeCAD",
            "Gmsh",
            "KiCad",
            "MNE",
            "NeuroKit2",
            "NumPy",
            "PyTorch CPU",
            "SciPy",
            "WFDB",
            "ngspice",
            "scikit-fem",
            "scikit-learn",
        ]
    );
    for entry in matrix.tools.values() {
        assert_ne!(entry.host_discovery.availability, Availability::Ready);
        assert_eq!(entry.host_discovery.executable_sha256, None);
    }
    let torch = &matrix.tools["PyTorch CPU"];
    assert_eq!(torch.declared_platforms, ["linux"]);
    assert_eq!(torch.declared_architectures, ["x86_64"]);
    let again = support_matrix(root.path(), &cancel).await.unwrap();
    assert_eq!(
        serde_json::to_vec(&matrix).unwrap(),
        serde_json::to_vec(&again).unwrap()
    );
    cancel.cancel();
    assert_eq!(
        support_matrix(root.path(), &cancel).await.unwrap_err().code,
        "cancelled"
    );
}

#[tokio::test]
async fn invalid_managed_installation_cannot_be_ready() {
    let root = tempfile::tempdir().unwrap();
    let plugin = athena_tooling::plugins::by_id("scientific-python").unwrap();
    if plugin.supported() {
        let token = CancellationToken::new();
        assert_eq!(
            discover(plugin, root.path(), &token)
                .await
                .unwrap()
                .availability,
            Availability::NotInstalled
        );
        std::fs::write(
            root.path().join(&plugin.manifest().plugin.sha256),
            b"invalid installation",
        )
        .unwrap();
        assert_eq!(
            discover(plugin, root.path(), &token)
                .await
                .unwrap()
                .availability,
            Availability::Unsupported
        );
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod unix {
    use super::*;
    use athena_tooling::plugins::{
        policy::{ExecutionPolicy, FilesystemPolicy, ResourceLimits},
        process::execute,
        InstallSource,
    };
    use std::{
        collections::BTreeMap, fs, os::unix::fs::PermissionsExt, path::Path, time::Duration,
    };

    fn limits(millis: u64) -> ResourceLimits {
        ResourceLimits {
            timeout: Duration::from_millis(millis),
            max_stream_bytes: 4096,
        }
    }

    #[tokio::test]
    async fn receipt_matches_real_binary_streams_exit_status_and_policy() {
        let root = tempfile::tempdir().unwrap();
        let output = execute(
            "binary-test",
            Path::new("/bin/sh"),
            &["-c", "printf abc; printf '\\000\\377' >&2; exit 7"],
            root.path(),
            limits(3000),
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        let r = &output.receipt;
        assert_eq!(r.tool_id, "binary-test");
        assert_eq!(r.program, Path::new("/bin/sh"));
        assert_eq!(r.platform, Platform::host());
        assert_eq!(r.exit_code, Some(7));
        assert!(!r.cancelled && !r.timed_out && r.streams_complete);
        assert_eq!(output.stdout, b"abc");
        assert_eq!(output.stderr, [0, 255]);
        assert_eq!((r.stdout_bytes, r.stderr_bytes), (3, 2));
        assert_eq!(
            r.stdout_sha256,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(r.stderr_sha256, athena_tooling::plugins::sha256(&[0, 255]));
        let policy = ExecutionPolicy::for_native_host(limits(3000));
        assert_eq!(r.policy_hash, policy.hash());
        assert_eq!(r.isolation_level, policy.isolation);
        let expected = if policy.filesystem == FilesystemPolicy::HostPermissions {
            PolicyVerification::UnverifiedByHostOS
        } else {
            PolicyVerification::Verified
        };
        assert_eq!(r.isolation_verification, expected);
    }

    #[tokio::test]
    async fn only_bounded_environment_reaches_the_program() {
        let root = tempfile::tempdir().unwrap();
        let link = root.path().join("link");
        let physical = root.path().join("work");
        fs::create_dir(&physical).unwrap();
        std::os::unix::fs::symlink(&physical, &link).unwrap();
        let output = execute(
            "env",
            Path::new("/usr/bin/env"),
            &[],
            &link,
            limits(3000),
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(output.receipt.exit_code, Some(0));
        let env = std::str::from_utf8(&output.stdout)
            .unwrap()
            .lines()
            .map(|line| line.split_once('=').unwrap())
            .collect::<BTreeMap<_, _>>();
        for key in [
            "HOME",
            "XDG_CACHE_HOME",
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "TMPDIR",
        ] {
            assert_eq!(Path::new(env[key]), physical.canonicalize().unwrap());
        }
        assert_eq!(env["LC_ALL"], "C.UTF-8");
        assert_eq!(env["PATH"], "/usr/bin:/bin");
        assert_eq!(env.len(), 7);
    }

    #[tokio::test]
    async fn timeout_kills_grandchild_holding_pipes_and_preserves_output() {
        let root = tempfile::tempdir().unwrap();
        let output = execute(
            "timeout",
            Path::new("/bin/sh"),
            &["-c", "printf started; sleep 15 & wait"],
            root.path(),
            limits(500),
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert!(output.receipt.timed_out && !output.receipt.cancelled);
        assert!(output.receipt.duration_ms >= 500 && output.receipt.duration_ms < 8000);
        assert!(output.receipt.streams_complete);
        assert_eq!(output.stdout, b"started");
        assert_eq!(
            output.receipt.stdout_sha256,
            athena_tooling::plugins::sha256(b"started")
        );
        assert_eq!(output.receipt.exit_code, None);
    }

    #[tokio::test]
    async fn cancellation_propagates_after_child_and_grandchild_start() {
        let root = tempfile::tempdir().unwrap();
        let token = CancellationToken::new();
        let child = execute(
            "cancel",
            Path::new("/bin/sh"),
            &["-c", "sleep 15 & printf diagnostics >&2; touch ready; wait"],
            root.path(),
            limits(6000),
            &token,
        );
        let signal = async {
            tokio::time::timeout(Duration::from_secs(4), async {
                while !root.path().join("ready").is_file() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            token.cancel();
        };
        let (output, ()) = tokio::join!(child, signal);
        let output = output.unwrap();
        assert!(
            output.receipt.cancelled
                && !output.receipt.timed_out
                && output.receipt.streams_complete
        );
        assert_eq!(output.stderr, b"diagnostics");
        assert_eq!(output.receipt.stderr_bytes, 11);
        let skipped = execute(
            "skipped",
            Path::new("/bin/sh"),
            &["-c", "touch unexpected"],
            root.path(),
            limits(2000),
            &token,
        )
        .await
        .unwrap();
        assert!(skipped.receipt.cancelled && !root.path().join("unexpected").exists());
        assert_eq!(
            skipped.receipt.isolation_verification,
            PolicyVerification::Declared
        );
    }

    #[tokio::test]
    async fn both_pipes_have_independent_caps() {
        let root = tempfile::tempdir().unwrap();
        let limits = ResourceLimits {
            max_stream_bytes: 3,
            ..limits(2000)
        };
        for script in ["printf 1234", "printf 1234 >&2"] {
            let err = execute(
                "limit",
                Path::new("/bin/sh"),
                &["-c", script],
                root.path(),
                limits,
                &CancellationToken::new(),
            )
            .await
            .unwrap_err();
            assert_eq!(err.code, "tool_output_limit");
        }
        let exact = execute(
            "limit",
            Path::new("/bin/sh"),
            &["-c", "printf 123; printf 123 >&2"],
            root.path(),
            limits,
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(
            (exact.receipt.stdout_bytes, exact.receipt.stderr_bytes),
            (3, 3)
        );
    }

    #[tokio::test]
    async fn registered_cli_requires_live_version_probe_and_unchanged_digest() {
        let plugin = athena_tooling::plugins::by_id("kicad").unwrap();
        if !plugin.supported() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let cli = root.path().join("test-cli");
        fs::write(
            &cli,
            b"#!/bin/sh\n[ \"$1\" = version ] && cat \"$0.version\"\n",
        )
        .unwrap();
        let version = root.path().join("test-cli.version");
        fs::write(&version, b"9.0.2\n").unwrap();
        fs::set_permissions(&cli, fs::Permissions::from_mode(0o700)).unwrap();
        let installs = root.path().join("installations");
        let token = CancellationToken::new();
        let env = plugin
            .install(&installs, InstallSource::Executable(&cli), &token)
            .await
            .unwrap();
        let observed = discover(plugin, &installs, &token).await.unwrap();
        assert_eq!(observed.availability, Availability::Ready);
        assert_eq!(observed.executable_sha256, Some(env.executable_sha256));
        fs::write(&version, b"8.0.0\n").unwrap();
        assert_eq!(
            discover(plugin, &installs, &token)
                .await
                .unwrap()
                .availability,
            Availability::Unsupported
        );
        fs::write(&cli, b"#!/bin/sh\necho 9.0.2\n").unwrap();
        assert_eq!(
            discover(plugin, &installs, &token)
                .await
                .unwrap()
                .availability,
            Availability::Unsupported
        );
    }
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn seatbelt_allows_writes_only_beneath_the_physical_workdir() {
    use athena_tooling::plugins::{policy::ResourceLimits, process::execute};
    use std::{fs, path::Path, time::Duration};
    let root = tempfile::tempdir().unwrap();
    let work = root.path().join("work");
    fs::create_dir(&work).unwrap();
    std::os::unix::fs::symlink(root.path(), work.join("outside")).unwrap();
    let out = execute(
        "writes",
        Path::new("/bin/sh"),
        &["-c", "touch inside && ! touch outside/forbidden"],
        &work,
        ResourceLimits {
            timeout: Duration::from_secs(3),
            max_stream_bytes: 4096,
        },
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(out.receipt.exit_code, Some(0));
    assert!(work.join("inside").is_file() && !root.path().join("forbidden").exists());
}

#[cfg(windows)]
#[tokio::test]
async fn windows_refuses_to_spawn_without_a_security_boundary() {
    use athena_tooling::plugins::{policy::ResourceLimits, process::execute};
    let root = tempfile::tempdir().unwrap();
    let err = execute(
        "refused",
        &root.path().join("never-spawn.exe"),
        &[],
        root.path(),
        ResourceLimits {
            timeout: std::time::Duration::from_secs(1),
            max_stream_bytes: 64,
        },
        &CancellationToken::new(),
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "engineering_platform");
}
