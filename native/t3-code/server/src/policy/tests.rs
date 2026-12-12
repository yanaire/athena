use super::*;
fn example(settings: Value, limits: Value) -> Result<Policy> {
    Policy::read(
        "fixture".into(),
        json!({"schemaVersion":1,"organization":"Company","settings":settings,"limits":limits}),
    )
}

#[test]
fn validates_settings_and_summarizes_only_public_fields() -> Result<()> {
    let policy = example(
        json!({"defaultRuntimeMode":{"value":"approval-required","locked":true},"storageCleanup.logsAfterDays":{"value":14,"locked":false}}),
        json!({"clients":["desktop","local-browser"],"connect":true,"telemetry":false,
            "updates":{"mode":"auto","feedUrl":"https://updates.invalid/private","allowNightly":false},
            "providers":{"allowedDrivers":["claudeAgent","codex"],"instances":{
                "claudeAgent":{"locked":true,"binaryPath":"/managed/cli","environment":[{"name":"CORP_SETTING","value":"private_value"}]},
                "codex":{"locked":false,"launchArgs":"-c model_provider=corp"}}}}),
    )?;
    assert_eq!(
        policy.summary,
        json!({"organization":"Company","lockedSettings":["defaultRuntimeMode"],
        "limits":{"clients":["desktop","local-browser"],"connect":false,"telemetry":false,
            "updates":{"mode":"auto","allowNightly":false},
            "providers":{"allowedDrivers":["claudeAgent","codex"],"lockedInstanceFields":{"claudeAgent":["config.binaryPath","environment.CORP_SETTING"]}}}})
    );
    assert!(policy.client("desktop") && policy.client("local-browser"));
    assert!(!policy.client("remote") && !policy.allows("connect"));
    Ok(())
}
#[test]
fn refuses_unknown_or_unenforceable_document_fields() {
    for (key, value, locked) in [
        ("unknown", json!(true), true),
        ("defaultThreadEnvMode", json!("unknown"), false),
        (
            "usageModelFilter",
            json!({"include":[{"provider":"codex"}]}),
            true,
        ),
        (
            "backgroundActivity",
            json!({"overrides":{"pauseWhenHostLockd":true}}),
            true,
        ),
        (
            "backgroundActivity.overrides.pauseWhenHostLocked",
            json!(true),
            false,
        ),
        ("storageCleanup.logsAfterDayz", json!(30), true),
        ("defaultRuntimeMode", json!("invalid"), true),
        ("defaultRuntimeMode", json!(null), true),
        ("projectSettingsOverrides", json!({}), true),
        ("providerInstances.work", json!({"driver":"codex"}), false),
        (
            "providerInstances",
            json!({"work":{"driver":"codex"}}),
            false,
        ),
        ("defaultModelSelection.model", json!("local"), true),
        ("compactIdleThreads", json!(false), true),
        ("storageCleanup.worktreeAfterDays", json!(7), true),
        ("providerInstances.codex.driver", json!("codex"), true),
        (
            "providerInstances",
            json!({"work":{"driver":"codex","config":{"apiKey":"test"}}}),
            true,
        ),
        ("observability.otlpTracesUrl", json!(""), true),
        ("cloudSpeechCredentials.openai", json!("test"), true),
    ] {
        assert!(
            example(json!({(key):{"value":value,"locked":locked}}), json!({})).is_err(),
            "accepted {key}"
        );
    }
    let typo = example(json!({}), json!({"maxRuntimeMod":"a-private-value"}))
        .err()
        .unwrap()
        .to_string();
    assert!(
        typo.contains("/limits/maxRuntimeMod") && !typo.contains("a-private-value"),
        "{typo}"
    );
    for limits in [
        json!({"futureLimit":true}),
        json!({"updates":{"mode":"auto","feedUrl":"http://example.invalid/mirror"}}),
        json!({"providers":{"allowedDrivers":["unknown"]}}),
        json!({"providers":{"instances":{"unknown":{"locked":true}}}}),
        json!({"providers":{"instances":{"pi":{"locked":true,"environment":[{"name":"X","value":"1"},{"name":"X","value":"2"}]}}}}),
        json!({"providers":{"instances":{"cursor":{"locked":true,"launchArgs":"--version"}}}}),
        json!({"providers":{"instances":{"codex":{"locked":true,"binaryPath":"  "}}}}),
        json!({"providers":{"instances":{"codex":{"locked":true,"launchArgs":"--flag 'unfinished"}}}}),
    ] {
        assert!(
            example(json!({}), limits.clone()).is_err(),
            "accepted {limits}"
        );
    }
    assert!(
        example(
            json!({"defaultRuntimeMode":{"locked":false,"value":"full-access"}}),
            json!({"maxRuntimeMode":"auto"})
        )
        .is_err()
    );
}
#[test]
fn optional_settings_preserve_absence_on_echo_and_reject_derived_writes() -> Result<()> {
    let policy = example(
        json!({"idleCompaction":{"value":"beforeCacheExpires","locked":true},
            "defaultThreadEnvMode":{"value":"worktree","locked":false},
            "usageModelFilter":{"value":{"include":[{"model":"model"}]},"locked":true},
            "backgroundActivity.overrides.pauseWhenHostLocked":{"value":true,"locked":true},
            "storageCleanup.logsAfterDays":{"value":12,"locked":false}}),
        json!({}),
    )?;
    let before = json!({"compactIdleThreads":false});
    let mut visible = before.clone();
    policy.apply_settings(&mut visible)?;
    assert_eq!(visible["compactIdleThreads"], true);
    assert_eq!(
        visible["backgroundActivity"]["overrides"]["pauseWhenHostLocked"],
        true
    );
    let patch = visible.clone();
    policy.check_changes(&before, &mut visible, &patch)?;
    assert_eq!(visible, before);
    assert!(
        policy
            .check_changes(&before, &mut before.clone(), &before)
            .is_err()
    );
    let policy = example(
        json!({"idleCompaction":{"value":"off","locked":false}}),
        json!({}),
    )?;
    let mut visible = json!({});
    policy.apply_settings(&mut visible)?;
    assert_eq!(visible["compactIdleThreads"], false);
    let patch = visible.clone();
    policy.check_changes(&json!({}), &mut visible, &patch)?;
    assert_eq!(visible, json!({}));
    Ok(())
}
#[test]
fn lock_checks_direct_and_legacy_writes_and_project_overrides() -> Result<()> {
    let policy = example(
        json!({"defaultAutoPull":{"locked":true,"value":false},"branchNamePrefix":{"locked":false,"value":"corp"}}),
        json!({"maxRuntimeMode":"auto-accept-edits"}),
    )?;
    let original = json!({"defaultAutoPull":true,"defaultRuntimeMode":"full-access",
        "projectAutoPullOverrides":{"lab":true},"projectSettingsOverrides":{"lab":{"defaultAutoPull":true,"defaultRuntimeMode":"auto"}}});
    let mut shown = original.clone();
    policy.apply_settings(&mut shown)?;
    assert_eq!(shown["branchNamePrefix"], "corp");
    assert_eq!(
        shown["projectSettingsOverrides"]["lab"]["defaultRuntimeMode"],
        "auto-accept-edits"
    );
    assert_eq!(
        shown["projectSettingsOverrides"]["lab"]["defaultAutoPull"],
        false
    );
    let patch = shown.clone();
    policy.check_changes(&original, &mut shown, &patch)?;
    assert_eq!(shown, original);
    for patch in [
        json!({"defaultAutoPull":true}),
        json!({"defaultRuntimeMode":"full-access"}),
        json!({"projectAutoPullOverrides":{"lab":true}}),
        json!({"projectSettingsOverrides":{"lab":{"defaultAutoPull":true}}}),
        json!({"projectSettingsOverrides":{"lab":{"defaultRuntimeMode":"auto"}}}),
    ] {
        let mut changed = original.clone();
        changed
            .as_object_mut()
            .unwrap()
            .extend(patch.as_object().unwrap().clone());
        assert!(
            policy
                .check_changes(&original, &mut changed, &patch)
                .is_err()
        );
    }
    Ok(())
}
#[test]
fn mode_owns_launch_fields_including_legacy_aliases_and_whole_environment() -> Result<()> {
    let policy = example(
        json!({}),
        json!({"maxRuntimeMode":"auto","providers":{"allowedDrivers":["codex"],"instances":{
            "codex":{"locked":false,"binaryPath":"/trusted","environment":[{"name":"CORP","value":"yes"}]}
        }}}),
    )?;
    let locks = &policy.summary["limits"]["providers"]["lockedInstanceFields"];
    assert_eq!(
        locks["claudeAgent"],
        json!([
            "config.binaryPath",
            "config.launchArgs",
            "config.homePath",
            "environment"
        ])
    );
    assert_eq!(
        locks["acpRegistry"],
        json!(["config.commandPath", "config.commandArgs", "environment"])
    );
    let before = json!({"providers":{"codex":{"binaryPath":"/old","commandPath":"/alias"}},
        "providerInstances":{"team":{"driver":"codex","config":{"launchArgs":"--existing","binaryPath":"/custom","commandArgs":["other"],"args":["alias"],"setupMode":"managed"},
            "environment":[{"name":"SPECIAL","value":"kept"}]}}});
    let mut shown = before.clone();
    providers::apply_limits(&policy, &mut shown)?;
    let team = &shown["providerInstances"]["team"];
    assert_eq!(team["config"], json!({"binaryPath":"/trusted"}));
    assert_eq!(
        team["environment"],
        json!([{"name":"CORP","value":"yes","sensitive":false}])
    );
    assert_eq!(
        shown["providers"]["codex"],
        json!({"binaryPath":"/trusted"})
    );
    assert_eq!(
        shown["providerInstances"]["codex"]["config"],
        team["config"]
    );
    for (field, value) in [
        ("commandPath", json!("another")),
        ("args", json!(["other"])),
        ("launchArgs", json!("--other")),
        ("setupMode", json!("managed2")),
    ] {
        let mut changed = shown.clone();
        changed["providerInstances"]["team"]["config"][field] = value;
        assert!(providers::check_changes(&policy, &before, &mut changed).is_err());
    }
    let mut added = shown.clone();
    added["providerInstances"]["team"]["environment"] = json!([{"name":"NEW","value":"test"}]);
    assert!(providers::check_changes(&policy, &before, &mut added).is_err());
    providers::check_changes(&policy, &before, &mut shown)?;
    assert_eq!(shown, before);
    Ok(())
}

// Exercise the desktop's in-process API, the same committed outbox consumed by
// the provider worker, and cold restarts. Each process loads policy just once.
// No local service, login, provider account or external network is required.
#[cfg(all(debug_assertions, t3_dev_policy))]
#[tokio::test(flavor = "current_thread")]
async fn managed_host_survives_removal_without_mutating_preferences() -> Result<()> {
    use crate::{Options, Workspace, config::providers as cli};
    use std::{env, fs, process::Command};
    const PHASE: &str = "T3_TEST_MANAGED_PHASE";
    let Ok(phase) = env::var(PHASE) else {
        let dir = tempfile::tempdir()?;
        let policy = dir.path().join("policy.json");
        let binary = dir.path().join("fixture-cli");
        let doc = json!({"schemaVersion":1,"organization":"Policy Test",
            "settings":{"defaultAutoPull":{"locked":true,"value":false},
                "favorites":{"locked":true,"value":[{"provider":"codex","model":"managed"}]},
                "branchNamePrefix":{"locked":false,"value":"managed-prefix"}},
            "limits":{"clients":["desktop","local-browser"],"telemetry":false,"maxRuntimeMode":"approval-required",
                "webhookTasks":false,"previewTunnel":false,"worktreeLayoutCommands":false,
                "updates":{"mode":"off","allowNightly":false},
                "providers":{"allowedDrivers":["codex"],"instances":{"codex":{"locked":true,"binaryPath":binary,
                    "launchArgs":"-c 'profile=policy test'","environment":[{"name":"MANAGED_FLAG","value":"expected"}]}}}}});
        fs::create_dir(dir.path().join("work"))?;
        for pass in ["initial", "managed", "restored"] {
            if pass == "managed" {
                fs::write(&policy, doc.to_string())?;
            }
            if pass == "restored" {
                fs::remove_file(&policy)?;
            }
            let output = Command::new(env::current_exe()?)
                .args([
                    "--exact",
                    "policy::tests::managed_host_survives_removal_without_mutating_preferences",
                    "--nocapture",
                ])
                .env(PHASE, pass)
                .env("T3_TEST_MANAGED_ROOT", dir.path())
                .env("T3CODE_DEV_MANAGED_POLICY_PATH", &policy)
                .env("T3CODE_CODEX_LAUNCH_ARGS", "must-not-inherit")
                .env("HOME", dir.path())
                .env("USERPROFILE", dir.path())
                .output()?;
            assert!(
                output.status.success()
                    && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
                "{pass}: {} {}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
        return Ok(());
    };
    let root = PathBuf::from(env::var_os("T3_TEST_MANAGED_ROOT").context("Missing fixture path")?);
    let work = root.join("work");
    let state = root.join("state");
    let host = crate::server::open_host(
        Options::new(work.clone(), state),
        String::new(),
        &crate::auth::secret(),
        0,
        Default::default(),
    )?;
    let ui = Workspace(host.clone());
    crate::local::check_managed_status(&host).await?;
    let project = ui.initial()["bootstrapProjectId"].clone();
    let initial = json!({"defaultAutoPull":true,"enablePreviewTunnel":true,"defaultRuntimeMode":"full-access",
        "favorites":[{"provider":"codex","model":"mine"}],
        "providerInstances":{"team":{"driver":"codex","config":{"binaryPath":"/original"},
            "environment":[{"name":"OLD_VAR","value":"original"}]}}});
    let config = ui.call("server.getConfig", json!({})).await?;
    if phase == "initial" {
        assert!(config.get("managedPolicy").is_none());
        assert_eq!(
            config["settings"]["defaultRuntimeMode"],
            "approval-required"
        );
        ui.call("server.updateSettings", json!({"patch":initial}))
            .await?;
        for (thread, provider, mode) in [
            ("old-mode", "team", "full-access"),
            ("old-provider", "pi", "approval-required"),
        ] {
            ui.call("orchestration.launchThread",json!({"commandId":format!("new-{thread}"),"threadId":thread,"projectId":project,
                "title":"Before policy","modelSelection":{"instanceId":provider,"model":"fixture"},
                "runtimeMode":mode,"interactionMode":"default","workspaceStrategy":{"type":"root"}})).await?;
            ui.call("orchestration.dispatchCommand",json!({"type":"message.dispatch","threadId":thread,"commandId":format!("queue-{thread}"),
                "messageId":format!("msg-{thread}"),"text":"held locally","dispatchMode":{"type":"start_immediately"}})).await?;
        }
        return Ok(());
    }
    if phase == "restored" {
        assert!(config.get("managedPolicy").is_none());
        let mut expected = initial;
        expected["branchNamePrefix"] = json!("other");
        assert_eq!(config["settings"], expected);
        return Ok(());
    }
    let settings = &config["settings"];
    assert_eq!(config["managedPolicy"]["organization"], "Policy Test");
    assert_eq!(config["managedPolicy"]["limits"]["connect"], false);
    assert_eq!(settings["defaultAutoPull"], false);
    assert_eq!(settings["enablePreviewTunnel"], false);
    assert_eq!(settings["defaultRuntimeMode"], "approval-required");
    assert_eq!(settings["branchNamePrefix"], "managed-prefix");
    assert_eq!(
        settings["favorites"],
        json!([{"provider":"codex","model":"managed"}])
    );
    assert_eq!(config["observability"]["localTracingEnabled"], false);
    let team = items(&config["providers"])
        .find(|p| p["instanceId"] == "team")
        .unwrap();
    assert_eq!(team["supportedRuntimeModes"], json!(["approval-required"]));
    assert!(items(&config["providers"]).any(|p| p["instanceId"] == "pi" && p["enabled"] == false));
    for patch in [
        json!({"defaultAutoPull":true}),
        json!({"favorites":[]}),
        json!({"setModelFavorites":[{"provider":"codex","model":"other","favorite":true}]}),
        json!({"setModelFavorites":[{"provider":"codex","model":"managed","favorite":false}]}),
        json!({"enablePreviewTunnel":true}),
        json!({"defaultRuntimeMode":"full-access"}),
        json!({"observability":{"otlpTracesUrl":"https://unused.invalid"}}),
        json!({"providers":{"codex":{"binaryPath":"/other"}}}),
        json!({"providerInstances":{"team":{"driver":"codex","config":{"commandPath":"/other"}}}}),
        json!({"providerInstances":{"work":{"driver":"pi"}}}),
        json!({"providerInstances":{"team":{"driver":"codex","environment":[{"name":"NEW","value":"other"}]}}}),
    ] {
        let err = ui
            .call("server.updateSettings", json!({"patch":patch}))
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("Policy Test"), "{patch}: {err}");
    }
    let returned=ui.call("server.updateSettings",json!({"patch":{"branchNamePrefix":"other",
        "defaultAutoPull":false,"enablePreviewTunnel":false,"defaultRuntimeMode":"approval-required",
        "providerInstances":settings["providerInstances"]}})).await?;
    assert_eq!(returned["branchNamePrefix"], "other");
    assert_eq!(returned["defaultAutoPull"], false);
    for (method, input) in [
        (
            "server.updateServer",
            json!({"channel":"latest","targetVersion":"1.2.3"}),
        ),
        ("server.commitDesktopUpdate", json!({"requestId":"unused"})),
        ("server.getNpmRelease", json!({"spec":"nightly"})),
        (
            "server.listTextGeneratorModels",
            json!({"id":"x","config":{"enabled":true}}),
        ),
        ("desktop.webhooks", json!({"enabled":true})),
        (
            "scheduledTasks.upsert",
            json!({"projectId":project,"title":"Hook","prompt":"Test","enabled":true,"runtimeMode":"approval-required","schedule":{"type":"webhook"}}),
        ),
        (
            "workspace.approveLayoutCommands",
            json!({"projectId":project,"approvals":[]}),
        ),
        (
            "orchestration.dispatchCommand",
            json!({"commandId":"raise","type":"thread.runtime-mode.set","threadId":"old-provider","runtimeMode":"auto"}),
        ),
        (
            "orchestration.launchThread",
            json!({"commandId":"bad-driver","projectId":project,"title":"Blocked","modelSelection":{"instanceId":"pi","model":"fixture"},"runtimeMode":"approval-required","interactionMode":"default","workspaceStrategy":{"type":"root"}}),
        ),
    ] {
        let err = ui.call(method, input).await.unwrap_err().to_string();
        assert!(err.contains("Policy Test"), "{method}: {err}");
    }
    for id in ["old-mode", "old-provider"] {
        let data = ui
            .call("orchestration.getThreadProjection", json!({"threadId":id}))
            .await?;
        let run = crate::required(&data["runs"][0], "id")?;
        // The prior process had no supervisor. Recovery must hold the
        // unclaimed message; resuming it must still enforce the new limits.
        assert_eq!(data["runs"][0]["status"], "queued");
        assert_eq!(data["runs"][0]["queueHeld"], true);
        assert!(host.claim(id, run)?.is_none());
        ui.call(
            "orchestration.dispatchCommand",
            json!({"type":"queue.resume","commandId":format!("resume-{id}"),"threadId":id}),
        )
        .await?;
        let err = host
            .claim(id, run)
            .err()
            .context("queue restriction missing")?;
        assert!(err.to_string().contains("Policy Test"), "{err}");
        let after = ui
            .call("orchestration.getThreadProjection", json!({"threadId":id}))
            .await?;
        assert_eq!(after["runs"][0]["id"], run);
        assert_eq!(after["runs"][0]["queueHeld"], false);
        assert_eq!(after["runs"][0]["status"], "queued");
        assert!(after["runs"][0]["startedAt"].is_null());
    }
    let profile = cli::runtime(&host.state, settings, "team");
    assert_eq!(profile["binaryPath"], json!(root.join("fixture-cli")));
    assert_eq!(
        launch_args("codex", &profile)?,
        ["-c", "profile=policy test"]
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let exe = root.join("fixture-cli");
        // This fixture prints only its arguments and two synthetic variable values.
        fs::write(
            &exe,
            "#!/bin/sh\nprintf '%s\\n' \"$@\" \"$MANAGED_FLAG\" \"$T3CODE_CODEX_LAUNCH_ARGS\"\n",
        )?;
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o700))?;
        let process = crate::worker::protocol::Process::launch(
            "codex",
            &profile,
            &work,
            "fixture",
            &["app-server", "--listen", "stdio://"],
        )?;
        let output = process.finish(4096).await?;
        assert_eq!(
            String::from_utf8(output)?,
            "app-server\n-c\nprofile=policy test\n--listen\nstdio://\nexpected\n\n"
        );
    }
    Ok(())
}
