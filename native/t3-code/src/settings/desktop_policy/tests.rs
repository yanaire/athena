use super::*;
use crate::locale::{Language, activate};
use serde_json::json;

#[test]
fn desktop_notices_follow_the_current_language_without_translating_the_organization() {
    let config = json!({"managedPolicy":{"organization":"연구소 Lab", "lockedSettings":["editor"],"limits":{"maxRuntimeMode":"approval-required","previewTunnel":false,"clients":[]}}});
    let p = Policy::from_config(&config);
    activate(Language::English);
    assert_eq!(p.reason(), "연구소 Lab has locked this setting.");
    assert_eq!(p.setting("editor.lang").unwrap(), p.reason());
    assert_eq!(
        p.setting("enablePreviewTunnel").unwrap(),
        "연구소 Lab restricts local server previews."
    );
    assert_eq!(
        p.denial("remote").unwrap(),
        "연구소 Lab restricts access from other devices."
    );
    assert_eq!(
        p.ceiling().unwrap(),
        "연구소 Lab limits permissions to Supervised or lower."
    );
    activate(Language::Korean);
    assert_eq!(p.reason(), p.shared.reason());
    assert_eq!(p.ceiling(), p.shared.ceiling());
    assert_eq!(p.denial("remote"), p.shared.denial("remote"));
    assert_eq!(
        p.setting("enablePreviewTunnel"),
        p.shared.setting("enablePreviewTunnel")
    );
    activate(Language::English);
    assert_eq!(p.organization(), Some("연구소 Lab"));
    assert!(p.ceiling().unwrap().contains("Supervised"));
}

#[test]
fn formatting_never_grants_or_denies_permissions_or_changes_effective_settings() {
    for mode in [
        Value::Null,
        json!("approval-required"),
        json!("auto-accept-edits"),
        json!("auto"),
        json!("full-access"),
        json!("future"),
    ] {
        for detailed in [false, true] {
            let config = if detailed {
                json!({"managedPolicy":{"lockedSettings":["providers.team","unrelated"],"limits":{
              "maxRuntimeMode":mode, "connect":false,"telemetry":false,"previewTunnel":false,
              "webhookTasks":false,"worktreeLayoutCommands":false,"browserCookieImport":false,
              "updates":{"mode":"off","allowNightly":false},"clients":["local-browser"],
              "providers":{"allowedDrivers":["codex"],"lockedInstanceFields":{"codex":["profile"]}}}}})
            } else {
                json!({})
            };
            let before = config.clone();
            let p = Policy::from_config(&config);
            let raw = managed_ui::Policy::from_config(&config);
            for locale in [Language::Korean, Language::English] {
                activate(locale);
                for key in [
                    "editor",
                    "providers",
                    "providers.team",
                    "providers.team.profile",
                    "providers.team2",
                    "enablePreviewTunnel",
                    "requireConnectDeviceApproval",
                    "observability",
                    "observability.otlpLogsUrl",
                    "observability2",
                ] {
                    assert_eq!(p.locked(key), raw.locked(key));
                    assert_eq!(p.pinned(key), raw.pinned(key));
                    assert_eq!(p.setting(key).is_some(), raw.setting(key).is_some());
                }
                for key in [
                    "connect",
                    "remote",
                    "local-browser",
                    "textGenerators",
                    "previewTunnel",
                    "telemetry",
                    "worktreeLayoutCommands",
                    "webhookTasks",
                    "browserCookieImport",
                    "updates",
                    "nightly",
                    "unknown",
                ] {
                    assert_eq!(p.denial(key).is_some(), raw.denial(key).is_some());
                    if is_ko() {
                        assert_eq!(p.denial(key), raw.denial(key));
                    } else if let Some(reason) = p.denial(key) {
                        assert!(
                            reason.starts_with("Your organization restricts ") && reason.is_ascii()
                        );
                    }
                }
                assert_eq!(p.ceiling().is_some(), raw.ceiling().is_some());
                for key in [
                    "approval-required",
                    "auto-accept-edits",
                    "auto",
                    "full-access",
                    "future",
                ] {
                    assert_eq!(p.mode_denied(key), raw.mode_denied(key));
                }
                for driver in ["codex", "claudeAgent", "unknown"] {
                    assert_eq!(p.driver_denied(driver), raw.driver_denied(driver));
                    assert_eq!(
                        p.provider_locked(driver, "profile.name"),
                        raw.provider_locked(driver, "profile.name")
                    );
                }
            }
            assert_eq!(config, before);
        }
    }
}
