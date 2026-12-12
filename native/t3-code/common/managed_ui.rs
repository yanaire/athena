//! Shared presentation rules for egui and Yew. The server owns enforcement.
//! Always read the *summary* alongside the effective settings, never the
//! machine policy document, and never copy the summary into user settings.
use serde_json::Value;

#[derive(Clone, Copy)]
pub struct Policy<'a>(&'a Value);

fn contains(parent: &str, key: &str) -> bool {
    parent == key
        || key
            .strip_prefix(parent)
            .is_some_and(|rest| rest.starts_with('.'))
}

fn strings(data: &Value) -> impl Iterator<Item = &str> {
    data.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

const MODES: [(&str, &str); 4] = [
    ("approval-required", "승인 필요"),
    ("auto-accept-edits", "편집 자동 승인"),
    ("auto", "자동 검토"),
    ("full-access", "전체 접근"),
];

impl<'a> Policy<'a> {
    pub fn from_config(config: &'a Value) -> Self {
        Self(&config["managedPolicy"])
    }

    pub fn organization(self) -> Option<&'a str> {
        self.0["organization"].as_str()
    }

    pub fn reason(self) -> String {
        format!(
            "{} 정책으로 잠긴 설정입니다.",
            self.organization().unwrap_or("조직")
        )
    }

    /// Like T3's isManagedSettingPath: an aggregate editor cannot overwrite a
    /// locked descendant, but a sibling's lock shouldn't block a single field.
    pub fn locked(self, path: &str) -> bool {
        strings(&self.0["lockedSettings"]).any(|item| contains(item, path) || contains(path, item))
    }

    /// For adding an entry to an open map, a lock on a different entry
    /// should not disable the entire Add button.
    pub fn pinned(self, path: &str) -> bool {
        strings(&self.0["lockedSettings"]).any(|item| contains(item, path))
    }

    pub fn setting(self, path: &str) -> Option<String> {
        if self.locked(path) {
            return Some(self.reason());
        }
        match path {
            "enablePreviewTunnel" => self.denial("previewTunnel"),
            "requireConnectDeviceApproval" => self.denial("connect"),
            _ if contains("observability", path) => self.denial("telemetry"),
            _ => None,
        }
    }

    pub fn denial(self, feature: &str) -> Option<String> {
        let limits = &self.0["limits"];
        let blocked = match feature {
            "updates" => limits["updates"]["mode"] == "off",
            "nightly" => limits["updates"]["allowNightly"] == false,
            "remote" | "local-browser" => {
                limits["clients"].is_array() && !strings(&limits["clients"]).any(|k| k == feature)
            }
            "textGenerators" => limits["providers"]["allowedDrivers"].is_array(),
            _ => limits[feature] == false,
        };
        blocked.then(|| {
            let label = match feature {
                "connect" => "T3 Connect",
                "remote" => "다른 기기에서 접속",
                "local-browser" => "로컬 브라우저 접속",
                "textGenerators" => "외부 텍스트 생성 API",
                "previewTunnel" => "로컬 서버 미리보기",
                "telemetry" => "진단 데이터 전송",
                "worktreeLayoutCommands" => "워크트리 스크립트 실행",
                "webhookTasks" => "웹훅 작업",
                "browserCookieImport" => "쿠키 가져오기",
                "updates" => "앱 업데이트",
                "nightly" => "Nightly 업데이트",
                _ => feature,
            };
            format!(
                "{} 정책으로 {label} 제한",
                self.organization().unwrap_or("조직")
            )
        })
    }

    pub fn mode_denied(self, mode: &str) -> bool {
        let Some(limit) = self.0["limits"]["maxRuntimeMode"].as_str() else {
            return false;
        };
        let level = |key: &str| MODES.iter().position(|(id, _)| *id == key);
        !matches!((level(mode),level(limit)), (Some(mode), Some(max)) if mode <= max)
    }

    pub fn ceiling(self) -> Option<String> {
        let limit = self.0["limits"]["maxRuntimeMode"].as_str()?;
        if limit == "full-access" {
            return None;
        }
        let (_, label) = MODES.iter().find(|(id, _)| *id == limit)?;
        Some(format!(
            "{} 정책으로 ‘{label}’까지만 허용됩니다.",
            self.organization().unwrap_or("조직")
        ))
    }

    pub fn driver_denied(self, driver: &str) -> bool {
        let allowed = &self.0["limits"]["providers"]["allowedDrivers"];
        allowed.is_array() && !strings(allowed).any(|value| value == driver)
    }

    pub fn provider_locked(self, driver: &str, field: &str) -> bool {
        let fields = &self.0["limits"]["providers"]["lockedInstanceFields"][driver];
        strings(fields).any(|path| contains(path, field))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn unmanaged_controls_keep_their_original_permissions() {
        for config in [
            Value::Null,
            json!({}),
            json!({"settings":{"managedPolicy":{"lockedSettings":["workflowsEnabled"]}}}),
        ] {
            let p = Policy::from_config(&config);
            assert!(p.organization().is_none());
            assert!(p.setting("workflowsEnabled").is_none());
            assert!(p.ceiling().is_none());
            assert!(p.denial("remote").is_none());
            assert!(!p.mode_denied("full-access"));
            assert!(!p.driver_denied("codex"));
        }
    }

    #[test]
    fn path_boundaries_preserve_siblings_and_map_additions() {
        let config = json!({"managedPolicy":{"organization":"Lab","lockedSettings":["agentFeedback","mcpServers.api","observability.otlpLogsUrl"]}});
        let p = Policy::from_config(&config);
        assert!(p.setting("agentFeedback.mode").unwrap().contains("Lab"));
        assert!(p.locked("mcpServers"));
        assert!(!p.pinned("mcpServers"));
        assert!(p.pinned("mcpServers.api"));
        assert!(!p.locked("mcpServers.api2"));
        assert!(!p.locked("observability.otlpMetricsUrl"));
        assert!(!p.locked("agent"));
    }

    #[test]
    fn capability_and_provider_locks_are_scoped() {
        let config = json!({"managedPolicy":{"organization":"Lab","lockedSettings":[],
            "limits":{"maxRuntimeMode":"auto-accept-edits","clients":["desktop"],
              "previewTunnel":false,"updates":{"mode":"auto","allowNightly":false},
              "providers":{"allowedDrivers":["codex"],"lockedInstanceFields":{"codex":["config.binaryPath","environment.PATH"],"pi":["environment"]}}}}});
        let p = Policy::from_config(&config);
        for (index, (mode, _)) in MODES.iter().enumerate() {
            assert_eq!(p.mode_denied(mode), index > 1);
        }
        assert!(p.ceiling().unwrap().contains("편집 자동 승인"));
        assert!(p.setting("enablePreviewTunnel").is_some());
        assert!(p.denial("remote").is_some());
        assert!(p.denial("updates").is_none());
        assert!(p.denial("nightly").is_some());
        assert!(p.driver_denied("pi"));
        assert!(!p.driver_denied("codex"));
        assert!(p.provider_locked("codex", "config.binaryPath"));
        assert!(p.provider_locked("codex", "environment.PATH"));
        assert!(!p.provider_locked("codex", "environment.PATH2"));
        assert!(!p.provider_locked("codex", "environment"));
        assert!(p.provider_locked("pi", "environment.PATH2"));
    }
}
